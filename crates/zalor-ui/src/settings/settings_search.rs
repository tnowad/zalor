//! Settings and features as search results (Zalo Android's "Settings" section of global
//! search): typing "dark" or "privacy" offers the page that has it.

use crate::components::list_row::ListRow;
use crate::components::text_field::{FieldStyle, TextField};
use crate::tokens::space;
use egui::{RichText, Ui};
use zalor_model::search::Query;

use crate::dialogs::Page;
use crate::i18n::{Lang, t, with_lang};
use crate::theme;

/// Results shown.
const MAX: usize = 4;

/// What can be found: the label on a settings page, and the page.
pub(crate) const ENTRIES: &[(&str, Page)] = &[
    ("settings.page_general", Page::General),
    ("settings.language", Page::General),
    ("settings.language_label", Page::General),
    ("settings.appearance", Page::General),
    ("settings.theme", Page::General),
    ("settings.theme_dark", Page::General),
    ("settings.theme_light", Page::General),
    ("settings.zoom", Page::General),
    ("settings.calls_media", Page::General),
    ("settings.pause_media_calls", Page::General),
    ("settings.keep_video_playing", Page::General),
    ("settings.stickers", Page::General),
    ("look.title", Page::General),
    ("look.accent", Page::General),
    ("look.density", Page::General),
    ("look.background_all", Page::General),
    ("settings.accessibility", Page::General),
    ("settings.high_contrast", Page::General),
    ("settings.reduce_motion", Page::General),
    ("settings.sticker_suggest", Page::General),
    ("settings.startup", Page::General),
    ("settings.autostart", Page::General),
    ("settings.start_minimized", Page::General),
    ("settings.close_to_tray", Page::General),
    ("settings.status_on_taskbar", Page::General),
    ("settings.security", Page::General),
    ("settings.keyring", Page::General),
    ("applock.row", Page::General),
    ("applock.with_screen", Page::General),
    ("sec_idle.title", Page::General),
    ("applock.biometric", Page::General),
    ("applock.hide_screen", Page::General),
    ("settings.messages", Page::General),
    ("settings.show_typing", Page::General),
    ("settings.react_button", Page::General),
    ("settings.double_click_reply", Page::General),
    ("settings.suggest_mentions", Page::General),
    ("settings.enter_sends", Page::General),
    ("settings.voice_sequence", Page::General),
    ("settings.auto_voice_text", Page::General),
    ("settings.open_at_last_seen", Page::General),
    ("settings.detect_qr", Page::General),
    ("ocr.search_setting", Page::General),
    ("settings.undo_delete", Page::General),
    ("writing.set_spellcheck", Page::General),
    ("writing.set_emoji_suggest", Page::General),
    ("writing.set_ask_mention_all", Page::General),
    ("settings.text_size", Page::General),
    ("settings.avatar_background", Page::General),
    ("settings.foreign_pictures", Page::General),
    ("settings.separate_tabs", Page::General),
    ("mediabox.setting", Page::General),
    ("settings.autoplay_videos", Page::General),
    ("settings.desktop", Page::General),
    ("settings.desktop_search", Page::General),
    ("sec_search.previews", Page::General),
    ("settings.sheet_paste", Page::General),
    ("settings.page_notifications", Page::Notifications),
    ("settings.notifications", Page::Notifications),
    ("settings.notify_enabled", Page::Notifications),
    ("settings.notify_direct", Page::Notifications),
    ("settings.notify_groups", Page::Notifications),
    ("settings.notify_sound", Page::Notifications),
    ("settings.notify_preview", Page::Notifications),
    ("settings.notify_preview_direct", Page::Notifications),
    ("settings.notify_preview_groups", Page::Notifications),
    ("settings.notify_reactions", Page::Notifications),
    ("settings.notify_birthdays", Page::Notifications),
    ("settings.notify_simple_bubble", Page::Notifications),
    ("settings.notify_muted_mentions", Page::Notifications),
    ("settings.notify_calls", Page::Notifications),
    ("settings.notify_lock_screen", Page::Notifications),
    ("settings.system_calls", Page::Notifications),
    ("settings.chat_heads", Page::Notifications),
    ("settings.chat_heads_direct", Page::Notifications),
    ("settings.chat_heads_collapse", Page::Notifications),
    ("settings.dnd", Page::Notifications),
    ("settings.follow_system_dnd", Page::Notifications),
    ("settings.background_delivery", Page::Notifications),
    ("settings.start_at_boot", Page::Notifications),
    ("settings.notify_car", Page::Notifications),
    ("home.section", Page::Notifications),
    ("home.message_text", Page::Notifications),
    ("settings.muted", Page::Notifications),
    ("callmute.title", Page::Notifications),
    ("autoreply.manage", Page::Notifications),
    ("settings.page_privacy", Page::Privacy),
    ("privacy.personal", Page::Privacy),
    ("phone.documents", Page::Privacy),
    ("privacy.show_birthday", Page::Privacy),
    ("privacy.msg_call_title", Page::Privacy),
    ("privacy.show_seen", Page::Privacy),
    ("privacy.allow_msg", Page::Privacy),
    ("privacy.allow_call", Page::Privacy),
    ("privacy.block_title", Page::Privacy),
    ("privacy.block_list", Page::Privacy),
    ("privacy.search_title", Page::Privacy),
    ("privacy.fr_title", Page::Privacy),
    ("privacy.my_qr", Page::Privacy),
    ("privacy.mutual_groups", Page::Privacy),
    ("privacy.name_card", Page::Privacy),
    ("privacy.recommend", Page::Privacy),
    ("security.title", Page::Privacy),
    ("e2ee.setup_card", Page::Privacy),
    ("e2ee.setup_button", Page::Privacy),
    ("hub.overview", Page::Privacy),
    ("hub.app_lock", Page::Privacy),
    ("hub.keys", Page::Privacy),
    ("hub.backups", Page::Privacy),
    ("hub.stored", Page::Privacy),
    ("hub.devices", Page::Privacy),
    ("leaves.title", Page::Privacy),
    ("leaves.zalo", Page::Privacy),
    ("leaves.notices", Page::Privacy),
    ("leaves.link", Page::Privacy),
    ("leaves.stickers", Page::Privacy),
    ("leaves.translate", Page::Privacy),
    ("leaves.voice", Page::Privacy),
    ("leaves.pictures", Page::Privacy),
    ("leaves.calls", Page::Privacy),
    ("leaves.move", Page::Privacy),
    ("leaves.update", Page::Privacy),
    ("leaves.browser", Page::Privacy),
    ("leaves.reports", Page::Privacy),
    ("hub.data", Page::Privacy),
    ("hub.data_history", Page::Privacy),
    ("hub.data_downloads", Page::Privacy),
    ("hub.data_pictures", Page::Privacy),
    ("hub.data_exports", Page::Privacy),
    ("hub.data_reports", Page::Privacy),
    ("hub.sign_out", Page::Privacy),
    ("settings.page_shortcuts", Page::Shortcuts),
    ("settings.shortcuts", Page::Shortcuts),
    ("settings.change_shortcuts", Page::Shortcuts),
    ("settings.screenshot_keys", Page::Shortcuts),
    ("settings.page_calls", Page::Calls),
    ("calls.microphone", Page::Calls),
    ("calls.speaker", Page::Calls),
    ("calls.camera", Page::Calls),
    ("calls.block_without_mic", Page::Calls),
    ("calls.block_without_speaker", Page::Calls),
    ("calls.check", Page::Calls),
    ("calls.history", Page::Calls),
    ("settings.page_storage", Page::Storage),
    ("storage.save_in", Page::Storage),
    ("storage.auto_title", Page::Storage),
    ("storage.auto_download", Page::Storage),
    ("storage.auto_videos", Page::Storage),
    ("storage.auto_max", Page::Storage),
    ("storage.allowed_ext", Page::Storage),
    ("storage.data", Page::Storage),
    ("export.title", Page::Storage),
    ("storage.chat_data", Page::Storage),
    ("storage.history_title", Page::Storage),
    ("ownerless.title", Page::Storage),
    ("settings.page_sync", Page::Sync),
    ("conv.sync_phone", Page::Sync),
    ("settings.sync_suggest", Page::Sync),
    ("backup.import_title", Page::Sync),
    ("backup.own_title", Page::Sync),
    ("move.title", Page::Sync),
    ("backup.with_history", Page::Sync),
    ("autobackup.title", Page::Sync),
    ("autobackup.enabled", Page::Sync),
    ("autobackup.thin", Page::Sync),
    ("autobackup.wifi_only", Page::Sync),
    ("autobackup.charging_only", Page::Sync),
    ("settings.page_help", Page::Help),
    ("help.diagnostics", Page::Help),
    ("words.features", Page::Help),
    ("help.whats_new", Page::Help),
    ("diag.report", Page::Help),
    ("diag.detailed", Page::Help),
    ("diag.checks", Page::Help),
    ("diag.last_crash", Page::Help),
    ("diag.log", Page::Help),
    ("diag.vitals", Page::Help),
    ("devcheck.title", Page::Help),
    ("devcheck.done", Page::Help),
    ("diag.testers", Page::Help),
    ("live.open", Page::Help),
    ("settings.page_about", Page::About),
    ("about.title", Page::About),
    ("desktop.check_updates", Page::About),
    ("desktop.shortcuts", Page::General),
    ("desktop.shortcuts_on", Page::General),
    ("desktop.sounds", Page::Notifications),
    ("desktop.updates", Page::About),
    ("desktop.check_auto", Page::About),
];

/// Whether the pages draw the row on a system (`std::env::consts::OS`; "" is the web). What is
/// not drawn is not found either.
fn drawn_on(key: &str, os: &str) -> bool {
    match key {
        // Start-up and the tray.
        "settings.startup"
        | "settings.autostart"
        | "settings.start_minimized"
        | "settings.close_to_tray"
        | "settings.status_on_taskbar" => !matches!(os, "android" | ""),
        // A phone has no keyring to choose, and no file dialog to back up with.
        "settings.keyring" | "backup.import_title" | "backup.own_title" => os != "android",
        "move.title" => !os.is_empty(),
        "leaves.update" => !matches!(os, "android" | ""),
        "applock.with_screen"
        | "settings.desktop"
        | "settings.desktop_search"
        | "sec_search.previews" => os == "linux",
        _ if key.starts_with("desktop.") => !matches!(os, "android" | ""),
        "settings.background_delivery"
        | "settings.start_at_boot"
        | "settings.keep_video_playing"
        | "settings.notify_car"
        | "home.section"
        | "home.message_text"
        | "settings.notify_lock_screen"
        | "applock.biometric"
        | "applock.hide_screen"
        | "phone.documents"
        | "settings.notify_simple_bubble"
        | "settings.chat_heads"
        | "settings.chat_heads_direct"
        | "settings.chat_heads_collapse" => os == "android",
        "settings.detect_qr" | "export.title" => !os.is_empty(),
        _ if key.starts_with("autobackup.") => !os.is_empty(),
        _ => true,
    }
}

/// The settings that have every word of `raw` in their Vietnamese or English label (accents
/// and case ignored), best first, by their key. One letter finds nothing.
fn hits(raw: &str, max: usize) -> Vec<(&'static str, Page)> {
    let Some(query) = Query::new(raw).filter(|_| raw.trim().chars().count() > 1) else {
        return Vec::new();
    };
    let mut found: Vec<(u32, &'static str, Page)> = ENTRIES
        .iter()
        .filter(|(key, _)| drawn_on(key, std::env::consts::OS))
        .filter_map(|&(key, page)| {
            let score = Lang::ALL
                .into_iter()
                .filter_map(|lang| with_lang(lang, || query.score(t(key))))
                .max()?;
            Some((score, key, page))
        })
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found.truncate(max);
    found.into_iter().map(|(_, k, p)| (k, p)).collect()
}

/// [`hits`] as the labels in the language shown.
pub(crate) fn matches(raw: &str) -> Vec<(&'static str, Page)> {
    hits(raw, MAX)
        .into_iter()
        .map(|(key, page)| (t(key), page))
        .collect()
}

fn jump_id() -> egui::Id {
    egui::Id::unique("zalor-setting-jump")
}

fn again_id() -> egui::Id {
    egui::Id::unique("zalor-setting-jump-again")
}

/// Set for the frame of a jump whose place was found the frame before.
fn placed_id() -> egui::Id {
    egui::Id::unique("zalor-setting-jump-placed")
}

/// The label a jump is still looking for.
pub(crate) fn pending(ctx: &egui::Context) -> Option<&'static str> {
    ctx.data(|d| d.get_temp::<&str>(jump_id()))
}

/// Whether the place of the pending jump is not known yet.
pub(crate) fn is_searching(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(placed_id())).is_none() && pending(ctx).is_some()
}

/// Jumps to `label` once more in the next frame, its place being known now.
pub(crate) fn again(ctx: &egui::Context, label: &'static str) {
    ctx.data_mut(|d| d.insert_temp(again_id(), label));
}

/// Asks the settings to scroll to the line or card titled `label`.
pub(crate) fn jump(ctx: &egui::Context, label: &'static str) {
    ctx.data_mut(|d| d.insert_temp(jump_id(), label));
    ctx.request_repaint();
}

/// Called where a setting is drawn: scrolls to it when it is the one asked for.
pub(crate) fn scroll_here(ctx: &egui::Context, label: &str, response: &egui::Response) {
    if ctx.data(|d| d.get_temp::<&str>(jump_id())) == Some(label) {
        response.scroll_to_me(Some(egui::Align::Center));
        ctx.data_mut(|d| d.remove::<&str>(jump_id()));
    }
}

/// After a page was drawn: a setting it did not show is not looked for on the next one.
pub(crate) fn arrived(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<&str>(jump_id()));
    // The one [`again`] asks for, and no more than once.
    let found = ctx.data_mut(|d| d.remove_temp::<&str>(again_id()));
    if let Some(label) = found {
        jump(ctx, label);
        ctx.data_mut(|d| d.insert_temp(placed_id(), true));
    } else {
        ctx.data_mut(|d| d.remove::<bool>(placed_id()));
    }
}

/// The search box of the settings.
pub(crate) fn field(ui: &mut Ui, query: &mut String) {
    TextField::new("zalor-settings-search", query)
        .hint(t("settings.search"))
        .style(FieldStyle::Filled)
        .width(ui.available_width())
        .show(ui);
}

fn row(ui: &mut Ui, label: &'static str) -> bool {
    ListRow::new(egui::Id::unique(("settings-hit", label)), label)
        .icon(crate::icons::GEAR_SIX)
        .show(ui)
        .clicked()
}

/// What the settings' own search found. Returns the page of the line clicked, having asked
/// to scroll to it.
pub(crate) fn results(ui: &mut Ui, query: &mut String) -> Option<Page> {
    if query.trim().is_empty() {
        return None;
    }
    let found = hits(query, usize::MAX);
    if found.is_empty() {
        ui.label(RichText::new(t("settings.search_none")).color(theme::palette(ui).text_secondary));
        return None;
    }
    let mut picked = None;
    for (key, page) in found {
        if row(ui, t(key)) {
            picked = Some(page);
            jump(ui.ctx(), t(key));
        }
    }
    if picked.is_some() {
        query.clear();
    }
    picked
}

/// The "Settings" section of the results. Returns the page clicked.
pub(crate) fn show(ui: &mut Ui, raw: &str) -> Option<Page> {
    let found = matches(raw);
    if found.is_empty() {
        return None;
    }
    let p = theme::palette(ui);
    let mut picked = None;
    ui.horizontal(|ui| {
        ui.add_space(space::L);
        ui.label(RichText::new(t("search.settings")).color(p.text_secondary));
    });
    for (label, page) in found {
        if row(ui, label) {
            picked = Some(page);
            jump(ui.ctx(), label);
        }
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_found_in_both_languages() {
        with_lang(Lang::En, || {
            assert_eq!(matches("dark"), [("Dark", Page::General)]);
            assert!(matches("privacy").iter().any(|m| m.1 == Page::Privacy));
            assert!(matches("d").is_empty());
        });
        with_lang(Lang::Vi, || {
            assert!(!matches(t("settings.page_privacy")).is_empty());
            // English words, and Vietnamese ones typed without accents.
            assert_eq!(hits("dark", 1), [("settings.theme_dark", Page::General)]);
        });
        with_lang(Lang::En, || {
            assert!(hits("thu phong", 4).contains(&("settings.zoom", Page::General)));
        });
    }

    #[test]
    fn rows_a_system_does_not_draw_are_not_found_on_it() {
        for tray in ["settings.close_to_tray", "settings.autostart"] {
            assert!(drawn_on(tray, "linux") && drawn_on(tray, "windows"));
            assert!(!drawn_on(tray, "android") && !drawn_on(tray, ""));
        }
        assert!(drawn_on("settings.background_delivery", "android"));
        assert!(!drawn_on("settings.background_delivery", "linux"));
        assert!(!drawn_on("applock.with_screen", "macos"));
        with_lang(Lang::En, || {
            let found = hits("background delivery", usize::MAX);
            assert_eq!(
                found.iter().any(|h| h.0 == "settings.background_delivery"),
                cfg!(target_os = "android")
            );
        });
    }

    /// An entry without its words would show as its key.
    #[test]
    fn every_entry_has_its_words() {
        for lang in Lang::ALL {
            with_lang(lang, || {
                for (key, _) in ENTRIES {
                    assert_ne!(t(key), *key, "{lang:?}");
                }
            });
        }
    }

    #[test]
    fn what_leaves_the_device_is_searchable() {
        for entry in crate::settings::outside::LIST {
            let found = ENTRIES.iter().any(|e| e.0 == entry.title);
            assert!(found, "{}", entry.title);
        }
    }

    /// A new switch or card on a settings page is listed here too.
    #[test]
    fn every_setting_is_listed() {
        // Every source file, so that a new page cannot be left out of this check.
        let mut folders = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut sources = Vec::new();
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).expect("the sources") {
                let path = entry.expect("an entry").path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|e| e == "rs")
                    // This file names the patterns; a group's statistics are no setting.
                    && !path.ends_with("settings_search.rs")
                    && !path.ends_with("group_admin/analyzer.rs")
                {
                    sources.push(std::fs::read_to_string(&path).expect("a source file"));
                }
            }
        }
        let mut missing = Vec::new();
        for source in &sources {
            let flat: String = source.split_whitespace().collect();
            for part in flat.split("switch::setting(").skip(1) {
                // Within the call itself.
                let call = part.split(");").next().unwrap_or_default();
                let key = call.split("t(\"").nth(1).and_then(|p| p.split('"').next());
                missing.extend(
                    key.filter(|k| !ENTRIES.iter().any(|e| e.0 == *k))
                        .map(str::to_owned),
                );
            }
            for part in flat.split("card(ui,t(\"").skip(1) {
                let key = part.split('"').next().unwrap_or_default();
                if !ENTRIES.iter().any(|e| e.0 == key) {
                    missing.push(key.to_owned());
                }
            }
        }
        assert_eq!(missing, Vec::<String>::new());
    }
}
