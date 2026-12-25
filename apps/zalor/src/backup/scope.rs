//! What of zalor's data, and of an archive, belongs to one account: an export holds the
//! signed-in account's only, and a restore writes nothing of anybody else's.

use std::collections::BTreeSet;
use zalor_ui::look::Backdrop;

use serde_json::Value;
use zalor_backend::backup::archive::{account_files, prefs_file};
use zalor_model::Snapshot;
use zalor_model::storage::{AUTO_DOWNLOAD_SIZES_MB, HISTORY_DAYS, HISTORY_SIZES_MB};
use zalor_ui::AccountPrefs;
use zalor_ui::account_prefs::FIELDS;

use super::history::History;
use super::{CACHE_FILE, HISTORY_FILE, MESSAGES_DIR};
use crate::settings::Settings;

const SETTINGS_FILE: &str = "settings.json";
/// The longest quick reaction a restore takes.
const MAX_REACTION_CHARS: usize = 8;

fn cache_owner(bytes: &[u8]) -> Option<String> {
    let snapshot: Snapshot = serde_json::from_slice(bytes).ok()?;
    Some(snapshot.account.user_id.as_str().to_owned())
}

/// What a restore takes from an archive for one account.
#[derive(Default)]
pub struct Scoped {
    /// The account's files, under the names they are written to.
    pub files: Vec<(String, Vec<u8>)>,
    /// The account's message history.
    pub messages: Option<Vec<u8>>,
    /// Imported messages that name no account: kept aside, to be claimed.
    pub unowned_history: Option<History>,
    pub settings: Option<Settings>,
    /// The account's mutes and the like.
    pub prefs: Option<AccountPrefs>,
    /// The archive's settings hold such preferences without saying whose: they were left.
    pub unowned_prefs: bool,
    /// The other accounts whose data was left in the archive.
    pub others: BTreeSet<String>,
}

/// Sorts the files of an archive for the signed-in account `uid`.
pub fn scope(files: Vec<(String, Vec<u8>)>, uid: &str) -> Scoped {
    let mut scoped = Scoped::default();
    let own = account_files(uid);
    let [own_cache, _, own_history, ..] = &own;
    let mut legacy_cache = None;
    let mut legacy_history = History::default();
    let own_prefs = prefs_file(uid);
    let own_messages = format!("{MESSAGES_DIR}/{uid}.json");
    // Whether anything in the archive is this account's.
    let mut named = false;
    for (name, data) in files {
        match name.as_str() {
            SETTINGS_FILE => {
                if let Ok(settings) = serde_json::from_slice::<Settings>(&data) {
                    scoped.others.extend(
                        settings
                            .app_lock
                            .0
                            .keys()
                            .chain(&settings.sync_handled)
                            .filter(|owner| *owner != uid)
                            .cloned(),
                    );
                    named |=
                        settings.app_lock.get(uid).is_some() || settings.sync_handled.contains(uid);
                    scoped.settings = Some(settings);
                }
            }
            CACHE_FILE => match cache_owner(&data) {
                Some(owner) if owner == uid => legacy_cache = Some(data),
                Some(owner) => {
                    scoped.others.insert(owner);
                }
                None => log::warn!("the backup's chat cache does not say whose it is: left out"),
            },
            HISTORY_FILE => {
                let Ok(history) = serde_json::from_slice::<History>(&data) else {
                    log::warn!("the backup's imported history cannot be read: left out");
                    continue;
                };
                match history.owner() {
                    Some(owner) if owner == uid => legacy_history = history,
                    Some(owner) => {
                        scoped.others.insert(owner);
                    }
                    None if history.message_count() > 0 => {
                        scoped.unowned_history = Some(history);
                    }
                    None => {}
                }
            }
            n if n == own_prefs => match serde_json::from_slice(&data) {
                Ok(prefs) => scoped.prefs = Some(prefs),
                Err(_) => log::warn!("the backup's account settings cannot be read: left out"),
            },
            n if n == own_cache => match cache_owner(&data) {
                // The name says whose; the chat cache says it too, and both must.
                Some(owner) if owner == uid => scoped.files.push((name, data)),
                Some(owner) => {
                    scoped.others.insert(owner);
                }
                None => log::warn!("the backup's chat cache does not say whose it is: left out"),
            },
            n if n == own_history => {
                let Ok(history) = serde_json::from_slice::<History>(&data) else {
                    log::warn!("the backup's imported history cannot be read: left out");
                    continue;
                };
                match history.owner() {
                    // Named for this account, holding another's.
                    Some(owner) if owner != uid => {
                        scoped.others.insert(owner);
                    }
                    _ => scoped.files.push((name, data)),
                }
            }
            n if own.iter().any(|file| file == n) => scoped.files.push((name, data)),
            n if n == own_messages => scoped.messages = Some(data),
            n => {
                let owner = n
                    .split_once('/')
                    .and_then(|(_, file)| file.strip_suffix(".json"));
                scoped.others.extend(owner.map(str::to_owned));
            }
        }
    }
    named |= scoped.messages.is_some()
        || !scoped.files.is_empty()
        || legacy_cache.is_some()
        || legacy_history.message_count() > 0;
    // An archive of an earlier version holds these for every account together: they are this
    // account's only when the archive names no other.
    if let Some(settings) = &scoped.settings
        && let Some(old) = legacy_prefs(&settings.extra)
    {
        if named && scoped.others.is_empty() {
            scoped.prefs.get_or_insert(old);
        } else {
            scoped.unowned_prefs = true;
        }
    }
    add_legacy_files(&mut scoped, &own, legacy_cache, &legacy_history);
    scoped
}

/// Puts what an earlier version kept in one file for every account, and is this account's, under
/// the names it has now.
fn add_legacy_files(
    scoped: &mut Scoped,
    own: &[String; 5],
    legacy_cache: Option<Vec<u8>>,
    legacy_history: &History,
) {
    let [own_cache, _, own_history, ..] = own;
    if let Some(data) = legacy_cache
        && !scoped.files.iter().any(|(n, _)| n == own_cache)
    {
        scoped.files.push((own_cache.clone(), data));
    }
    if legacy_history.message_count() > 0 {
        match scoped.files.iter_mut().find(|(n, _)| n == own_history) {
            Some((_, data)) => {
                if let Ok(mut history) = serde_json::from_slice::<History>(data) {
                    history.absorb(legacy_history);
                    if let Ok(merged) = serde_json::to_vec(&history) {
                        *data = merged;
                    }
                }
            }
            None => {
                if let Ok(data) = serde_json::to_vec(legacy_history) {
                    scoped.files.push((own_history.clone(), data));
                }
            }
        }
    }
}

fn legacy_prefs(fields: &serde_json::Map<String, Value>) -> Option<AccountPrefs> {
    let old: serde_json::Map<String, Value> = FIELDS
        .iter()
        .filter_map(|key| Some(((*key).to_owned(), fields.get(*key)?.clone())))
        .collect();
    let old: AccountPrefs = serde_json::from_value(Value::Object(old)).ok()?;
    (old != AccountPrefs::default()).then_some(old)
}

/// The settings after a restore by `uid`. An archive can come from anyone, so this takes from
/// it only what is named here, over this computer's settings. The pattern lists every field: a
/// new setting does not compile until it is put on one side.
#[expect(clippy::too_many_lines, reason = "every setting, named once or twice")]
pub fn restored_settings(kept: &Settings, restored: Settings, uid: &str) -> Settings {
    let Settings {
        // Looks and habits: the archive's.
        close_to_tray,
        notifications,
        ui_zoom_percent,
        chat_list_width,
        sidebar_collapsed,
        info_panel_open,
        theme,
        language,
        notify_sound,
        notify_calls,
        notify_muted_mentions,
        dnd,
        follow_system_dnd,
        notify_direct,
        notify_groups,
        notify_reactions,
        notify_birthdays,
        sheet_paste,
        status_on_taskbar,
        pause_media_in_calls,
        sticker_suggest,
        show_typing,
        double_click_reply,
        suggest_mentions,
        chat,
        avatar_background,
        look,
        access,
        screenshot_keys,
        sync_suggest,
        react_button,
        // Its sounds are the archive's; what runs by itself stays as it is here.
        desktop,
        emoji,
        // The archive's, within limits.
        quick_reaction,
        files,
        // The archive's only where it shows or unlocks less.
        show_preview,
        preview_direct,
        preview_groups,
        desktop_search,
        desktop_search_previews,
        lock_with_screen,
        lock_after_idle,
        pictures_from_anywhere,
        // This account's own only.
        app_lock,
        sync_handled,
        // This computer's: how it starts, where it keeps the login, its window, what is muted
        // for the moment.
        autostart: _,
        start_minimized: _,
        store_in_keyring: _,
        window: _,
        dnd_until_ms: _,
        muted_until_ms: _,
        // Every account's preferences stay as they are here; the restore's own are put in by
        // the caller ([`restored_prefs`]).
        mute_exceptions: _,
        muted_callers: _,
        account: _,
        unowned_declined: _,
        accounts: _,
        unowned: _,
        translate_allowed: _,
        favorites: _,
        mutes: _,
        mutes_synced: _,
        chat_backdrops: _,
        gallery: _,
        extra: _,
    } = restored;
    let mut new = Settings {
        desktop: zalor_ui::desktop_prefs::DesktopPrefs {
            sounds: desktop.sounds,
            ..kept.desktop
        },
        close_to_tray,
        notifications,
        ui_zoom_percent,
        chat_list_width,
        sidebar_collapsed,
        info_panel_open,
        theme,
        language,
        notify_sound,
        notify_calls,
        notify_muted_mentions,
        dnd,
        follow_system_dnd,
        notify_direct,
        notify_groups,
        notify_reactions,
        notify_birthdays,
        sheet_paste,
        status_on_taskbar,
        pause_media_in_calls,
        sticker_suggest,
        show_typing,
        double_click_reply,
        suggest_mentions,
        chat,
        avatar_background,
        look,
        access,
        screenshot_keys,
        sync_suggest,
        react_button,
        emoji,
        show_preview: kept.show_preview && show_preview,
        preview_direct: kept.preview_direct && preview_direct,
        preview_groups: kept.preview_groups && preview_groups,
        desktop_search: kept.desktop_search && desktop_search,
        desktop_search_previews: kept.desktop_search_previews && desktop_search_previews,
        lock_with_screen: kept.lock_with_screen || lock_with_screen,
        // A backup never makes the lock come later: the shorter of the two times that are on.
        lock_after_idle: match (kept.lock_after_idle, lock_after_idle) {
            (0, other) | (other, 0) => other,
            (here, there) => here.min(there),
        },
        pictures_from_anywhere: kept.pictures_from_anywhere && pictures_from_anywhere,
        ..kept.clone()
    };
    // A picture is a path of the device that made the archive: the one chosen here stays.
    if matches!(new.look.backdrop, Backdrop::Picture { .. }) {
        new.look.backdrop = kept.look.backdrop.clone();
    }
    // A reaction is sent to other people: an emoji or a code, not a text.
    if quick_reaction.chars().count() <= MAX_REACTION_CHARS {
        new.quick_reaction = quick_reaction;
    }
    // Not where files are saved, nor which types open without asking.
    new.files.auto_download = files.auto_download;
    // Never a smaller limit than here: it would remove messages without saying so.
    let looser = |new: u32, kept: u32| new == 0 || (kept != 0 && new > kept);
    if HISTORY_SIZES_MB.contains(&files.history_max_mb)
        && looser(files.history_max_mb, new.files.history_max_mb)
    {
        new.files.history_max_mb = files.history_max_mb;
    }
    if HISTORY_DAYS.contains(&files.history_max_days)
        && looser(files.history_max_days, new.files.history_max_days)
    {
        new.files.history_max_days = files.history_max_days;
    }
    new.files.auto_download_videos = files.auto_download_videos;
    if AUTO_DOWNLOAD_SIZES_MB.contains(&files.auto_download_max_mb) {
        new.files.auto_download_max_mb = files.auto_download_max_mb;
    }
    // A passcode set here stays; one of the account's own from the archive can only add a lock.
    if new.app_lock.get(uid).is_none()
        && let Some(entry) = app_lock.0.get(uid)
    {
        new.app_lock.set(uid, entry.clone());
    }
    if sync_handled.contains(uid) {
        new.sync_handled.insert(uid.to_owned());
    }
    new
}

/// The account's preferences after a restore: the call exceptions and quick contacts of the
/// archive. The mutes stay those here (they are written to the account on the server, which an
/// old archive must not change), and so does the consent to translate, which only the user gives.
pub fn restored_prefs(kept: AccountPrefs, restored: AccountPrefs) -> AccountPrefs {
    // As for every chat's background: no picture path is taken from the archive, and one
    // chosen here stays unless the archive has another kind for that chat.
    let mut backdrops = restored.backdrops;
    backdrops.retain(|_, b| !matches!(b, Backdrop::Picture { .. }));
    for (conv, local) in &kept.backdrops {
        if matches!(local, Backdrop::Picture { .. }) {
            backdrops
                .entry(conv.clone())
                .or_insert_with(|| local.clone());
        }
    }
    AccountPrefs {
        mute_exceptions: restored.mute_exceptions,
        muted_callers: restored.muted_callers,
        favorites: restored.favorites,
        backdrops,
        ..kept
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::testing::history;
    use zalor_backend::backup::archive::place_of;

    /// A file named for the signed-in account is not taken on its name alone, and no name
    /// reaches outside the folders of the archive.
    #[test]
    fn a_hostile_archive_cannot_pass_as_this_accounts() {
        let other = history(&[("1", &["1", "other"])]);
        let scoped = scope(
            vec![
                (
                    "imported-history/me.json".to_owned(),
                    serde_json::to_vec(&other).unwrap(),
                ),
                (
                    "chat-cache/me.json".to_owned(),
                    b"not a chat cache".to_vec(),
                ),
                ("accounts/me.json".to_owned(), b"{half".to_vec()),
            ],
            "me",
        );
        assert!(scoped.files.is_empty() && scoped.prefs.is_none());
        assert_eq!(scoped.others.iter().collect::<Vec<_>>(), ["other"]);
        for name in [
            "accounts/../settings.json",
            "accounts/unowned-data.json",
            "drafts/..\\x.json",
            "drafts//etc/passwd.json",
            "/chat-cache/me.json",
            "attachments/me.json",
            "e2ee/me.json",
            "accountsx/me.json",
        ] {
            assert_eq!(place_of(name), None, "{name}");
        }
    }

    /// Where files go and which file types open without asking are this computer's choice:
    /// a crafted archive must not make a program file open unasked.
    #[test]
    fn a_restore_keeps_this_machines_save_folder_and_trusted_types() {
        let kept = Settings::default();
        let mut archived = Settings::default();
        archived.files.save_dir = Some("/somewhere/else".into());
        archived.files.trusted_extensions = vec!["sh".into()];
        archived.files.auto_download = false;
        let restored = restored_settings(&kept, archived, "me");
        assert_eq!(restored.files.save_dir, None);
        assert!(restored.files.trusted_extensions.is_empty());
        // The rest of the choices do travel.
        assert!(!restored.files.auto_download);
    }

    /// A crafted archive cannot loosen anything or speak for the user.
    #[test]
    fn a_restore_takes_nothing_it_is_not_allowed_to() {
        let kept = Settings {
            show_preview: false,
            preview_direct: false,
            preview_groups: false,
            desktop_search: false,
            ..Settings::default()
        };
        let mut archived = Settings {
            lock_with_screen: false,
            autostart: true,
            store_in_keyring: false,
            dnd_until_ms: i64::MAX,
            muted_until_ms: i64::MAX,
            quick_reaction: "a whole sentence".into(),
            theme: zalor_ui::ThemeChoice::Dark,
            ..Settings::default()
        };
        archived.files.auto_download_max_mb = u32::MAX;
        archived.window.maximized = true;
        archived.extra.insert("mutes".into(), Value::Null);
        let restored = restored_settings(&kept, archived, "me");
        assert_eq!(
            restored,
            Settings {
                theme: zalor_ui::ThemeChoice::Dark,
                ..kept
            }
        );

        let mut here = AccountPrefs::default();
        here.mutes.mute("u:a", 5);
        let mut theirs = AccountPrefs::default();
        theirs.mutes.mute("u:b", 5);
        theirs.translate_allowed.insert("u:c".into());
        theirs.favorites.insert("u:d".into());
        let restored = restored_prefs(here.clone(), theirs);
        assert_eq!(restored.mutes, here.mutes);
        assert!(restored.translate_allowed.is_empty());
        assert!(restored.favorites.contains("u:d"));
    }

    #[test]
    fn a_picture_path_from_an_archive_is_never_taken() {
        let picture = |path: &str| Backdrop::Picture {
            path: path.into(),
            dim: 10,
        };
        let mut kept = Settings::default();
        kept.look.backdrop = picture("/here/all.png");
        let mut from = kept.clone();
        from.look.backdrop = picture("/there/all.png");
        from.access.high_contrast = true;
        let new = restored_settings(&kept, from.clone(), "1");
        assert_eq!(new.look.backdrop, picture("/here/all.png"));
        assert!(new.access.high_contrast);
        from.look.backdrop = Backdrop::Colour(1);
        let new = restored_settings(&kept, from, "1");
        assert_eq!(new.look.backdrop, Backdrop::Colour(1));

        let chats = |entries: &[(&str, Backdrop)]| AccountPrefs {
            backdrops: entries
                .iter()
                .map(|(conv, b)| ((*conv).to_owned(), b.clone()))
                .collect(),
            ..AccountPrefs::default()
        };
        let kept = chats(&[("a", picture("/here/a")), ("b", picture("/here/b"))]);
        let from = chats(&[
            ("a", picture("/there/a")),
            ("b", Backdrop::Colour(2)),
            ("c", picture("/there/c")),
            ("d", Backdrop::Pattern(0)),
        ]);
        assert_eq!(
            restored_prefs(kept, from).backdrops,
            chats(&[
                ("a", picture("/here/a")),
                ("b", Backdrop::Colour(2)),
                ("d", Backdrop::Pattern(0)),
            ])
            .backdrops
        );
    }

    #[test]
    fn a_restore_never_brings_a_smaller_history_limit() {
        let mut kept = Settings::default();
        kept.files.history_max_mb = 0;
        kept.files.history_max_days = 30;
        let mut archived = Settings::default();
        archived.files.history_max_mb = 256;
        archived.files.history_max_days = 0;
        let restored = restored_settings(&kept, archived, "me");
        assert_eq!(restored.files.history_max_mb, 0, "it would remove messages");
        assert_eq!(restored.files.history_max_days, 0, "a larger one is taken");
    }
}
