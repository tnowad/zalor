//! Settings and features as search results (Zalo Android's "Settings" section of global
//! search): typing "dark" or "privacy" offers the page that has it.

use crate::components::list_row::ListRow;
use crate::tokens::space;
use egui::{RichText, Ui};
use zalor_model::search::Query;

use crate::dialogs::Page;
use crate::i18n::t;
use crate::theme;

/// Results shown.
const MAX: usize = 4;

/// What can be found: the label on a settings page, and the page.
const ENTRIES: &[(&str, Page)] = &[
    ("settings.page_general", Page::General),
    ("settings.language", Page::General),
    ("settings.appearance", Page::General),
    ("settings.theme_dark", Page::General),
    ("settings.theme_light", Page::General),
    ("settings.zoom", Page::General),
    ("look.title", Page::General),
    ("look.accent", Page::General),
    ("look.background_all", Page::General),
    ("settings.high_contrast", Page::General),
    ("settings.reduce_motion", Page::General),
    ("settings.autostart", Page::General),
    ("settings.close_to_tray", Page::General),
    ("settings.enter_sends", Page::General),
    ("settings.hd_photos", Page::General),
    ("settings.sticker_suggest", Page::General),
    ("settings.show_typing", Page::General),
    ("settings.auto_voice_text", Page::General),
    ("settings.separate_tabs", Page::General),
    ("settings.screenshot_keys", Page::General),
    ("settings.page_notifications", Page::Notifications),
    ("settings.notify_sound", Page::Notifications),
    ("settings.notify_preview", Page::Notifications),
    ("settings.dnd", Page::Notifications),
    ("settings.muted", Page::Notifications),
    ("settings.page_privacy", Page::Privacy),
    ("settings.page_shortcuts", Page::Shortcuts),
    ("settings.page_calls", Page::Calls),
    ("settings.page_storage", Page::Storage),
    ("settings.page_sync", Page::Sync),
    ("settings.page_about", Page::About),
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    ("desktop.check_updates", Page::About),
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    ("desktop.shortcuts", Page::General),
];

/// The settings whose label has every word of `raw` (accents and case ignored), best first.
/// One letter finds nothing.
pub(crate) fn matches(raw: &str) -> Vec<(&'static str, Page)> {
    let Some(query) = Query::new(raw).filter(|_| raw.trim().chars().count() > 1) else {
        return Vec::new();
    };
    let mut found: Vec<(u32, &'static str, Page)> = ENTRIES
        .iter()
        .filter_map(|&(key, page)| query.score(t(key)).map(|s| (s, t(key), page)))
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found
        .into_iter()
        .take(MAX)
        .map(|(_, l, p)| (l, p))
        .collect()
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
        let row = ListRow::new(egui::Id::unique(("settings-hit", label)), label)
            .icon(crate::icons::GEAR_SIX);
        if row.show(ui).clicked() {
            picked = Some(page);
        }
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Lang, with_lang};

    #[test]
    fn settings_are_found_in_both_languages() {
        with_lang(Lang::En, || {
            assert_eq!(matches("dark"), [("Dark", Page::General)]);
            assert!(matches("privacy").iter().any(|m| m.1 == Page::Privacy));
            assert!(matches("d").is_empty());
        });
        with_lang(Lang::Vi, || {
            assert!(!matches(t("settings.page_privacy")).is_empty());
        });
    }
}
