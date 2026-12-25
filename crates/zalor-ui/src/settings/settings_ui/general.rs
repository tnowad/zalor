//! The General page of Settings.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use super::*;
use crate::desktop_facts;
use crate::idle_lock::CHOICES;
use crate::platform::device::Biometric;

/// What pasting copied spreadsheet cells does.
fn sheet_paste_card(ui: &mut Ui, prefs: &mut AppPrefs) {
    card(ui, t("settings.sheet_paste"), |ui| {
        let options = [
            (SheetPaste::Ask, t("settings.sheet_paste_ask")),
            (SheetPaste::Photo, t("composer.sheet_photo")),
            (SheetPaste::Text, t("composer.sheet_text")),
        ];
        radio::show(ui, "sheet-paste", &options, &mut prefs.sheet_paste);
    });
}

/// The sticker suggestions switch.
fn sticker_card(ui: &mut Ui, prefs: &mut AppPrefs) {
    card(ui, t("settings.stickers"), |ui| {
        switch::setting(
            ui,
            &mut prefs.sticker_suggest,
            t("settings.sticker_suggest"),
            Some(t("settings.sticker_suggest_hint")),
            true,
        );
    });
}

/// Accent, message spacing and the background of every chat.
fn look_card(ui: &mut Ui, prefs: &mut AppPrefs) {
    card(ui, t("look.title"), |ui| {
        crate::backdrop_ui::accent_row(ui, &mut prefs.look.accent);
        ui.add_space(space::S);
        ui.label(t("look.density"));
        let densities = [
            (Density::Compact, t("look.density_compact")),
            (Density::Comfortable, t("look.density_comfortable")),
        ];
        radio::show(ui, "density", &densities, &mut prefs.look.density);
        ui.add_space(space::S);
        if Button::secondary(t("look.background_all"))
            .show(ui)
            .clicked()
        {
            crate::backdrop_ui::request(ui.ctx(), None);
        }
    });
}

/// The line under the login's storage: where it is, in the words of the device.
pub(crate) fn login_status(storage: LoginStorage, phone: bool) -> &'static str {
    t(match storage {
        LoginStorage::None => "settings.keyring_status_none",
        LoginStorage::Keyring if phone => "settings.phone_status_protected",
        LoginStorage::Keyring => "settings.keyring_status_keyring",
        LoginStorage::File | LoginStorage::FileKeyringUnavailable if phone => {
            "settings.phone_status_unprotected"
        }
        LoginStorage::File => "settings.keyring_status_file",
        LoginStorage::FileKeyringUnavailable => "settings.keyring_status_unavailable",
    })
}

/// High contrast and reduced motion.
fn access_switches(ui: &mut Ui, prefs: &mut AppPrefs) {
    for (value, label, hint) in [
        (
            &mut prefs.access.high_contrast,
            t("settings.high_contrast"),
            t("settings.high_contrast_hint"),
        ),
        (
            &mut prefs.access.reduce_motion,
            t("settings.reduce_motion"),
            t("settings.reduce_motion_hint"),
        ),
    ] {
        switch::setting(ui, value, label, Some(hint), true);
    }
}

/// Autostart and what closing the window does.
fn startup_card(ui: &mut Ui, prefs: &mut AppPrefs) {
    card(ui, t("settings.startup"), |ui| {
        switch::setting(
            ui,
            &mut prefs.autostart,
            t("settings.autostart"),
            Some(t("settings.autostart_hint")),
            true,
        );
        if desktop_facts::autostart_refused() {
            note(ui, t("sec_fp.autostart_refused"));
        }
        let autostart = prefs.autostart;
        switch::setting(
            ui,
            &mut prefs.start_minimized,
            t("settings.start_minimized"),
            None,
            autostart,
        );
        switch::setting(
            ui,
            &mut prefs.close_to_tray,
            t("settings.close_to_tray"),
            Some(t("settings.close_to_tray_hint")),
            true,
        );
        if !desktop_facts::tray_shown() {
            note(ui, t("sec_fp.no_tray"));
        }
        switch::setting(
            ui,
            &mut prefs.status_on_taskbar,
            t("settings.status_on_taskbar"),
            None,
            true,
        );
    });
}

pub(crate) fn general(
    ui: &mut Ui,
    prefs: &mut AppPrefs,
    state: &State,
    actions: &mut Vec<DialogAction>,
) {
    // Asked for at sign-in; again while the page is open if that failed.
    if !state.privacy().loaded() {
        actions.push(DialogAction::PrivacyLoad);
    }
    card(ui, t("settings.language"), |ui| {
        let label = t("settings.language_label");
        section::setting(ui, label, None, LANGUAGE_WIDTH, |ui| {
            let mut options = vec![(None, t("settings.language_system"))];
            options.extend(Lang::ALL.into_iter().map(|l| (Some(l), l.native_name())));
            Dropdown::new("zalor-language", label)
                .width(LANGUAGE_WIDTH)
                .show(ui, &options, &mut prefs.language);
        });
        note(ui, t("settings.language_note"));
    });
    card(ui, t("settings.appearance"), |ui| {
        zoom_row(ui);
        ui.label(t("settings.theme"));
        let options = ThemeChoice::ALL.map(|c| (c, t(c.label_key())));
        radio::show(ui, "theme", &options, &mut prefs.theme);
        note(ui, t("settings.theme_note"));
    });
    card(ui, t("settings.calls_media"), |ui| {
        switch::setting(
            ui,
            &mut prefs.pause_media_in_calls,
            t("settings.pause_media_calls"),
            Some(t("settings.pause_media_calls_hint")),
            true,
        );
    });
    sticker_card(ui, prefs);
    // Autostart and the tray are a desktop's.
    if !cfg!(any(target_os = "android", target_arch = "wasm32")) {
        startup_card(ui, prefs);
    }
    card(ui, t("settings.security"), |ui| {
        // A phone always seals the login: there is no keyring to choose or to name.
        let phone = cfg!(target_os = "android");
        if !phone {
            switch::setting(
                ui,
                &mut prefs.keyring,
                t("settings.keyring"),
                Some(t("settings.keyring_hint")),
                true,
            );
        }
        note(ui, login_status(prefs.login_storage, phone));
        zalo_lock_row(ui, prefs, state);
        lock_with_screen_row(ui, prefs, desktop_facts::screen_lock_watched());
        // Only Linux follows the screen's lock, and there not on every desktop.
        let watched = cfg!(target_os = "linux") && desktop_facts::screen_lock_watched();
        idle_row(ui, prefs, watched);
    });
    messages_card(ui, prefs, state, actions);
    look_card(ui, prefs);
    // Only Linux has a desktop search to join (KRunner, GNOME Shell).
    if cfg!(target_os = "linux") {
        card(ui, t("settings.desktop"), |ui| {
            switch::setting(
                ui,
                &mut prefs.desktop_search,
                t("settings.desktop_search"),
                Some(t("settings.desktop_search_hint")),
                true,
            );
            if desktop_facts::in_flatpak() {
                note(ui, t("sec_fp.search"));
            }
            let on = prefs.desktop_search;
            switch::setting(
                ui,
                &mut prefs.desktop_search_previews,
                t("sec_search.previews"),
                Some(t("sec_search.previews_hint")),
                on,
            );
        });
    }
    sheet_paste_card(ui, prefs);
    card(ui, t("settings.accessibility"), |ui| {
        access_switches(ui, prefs);
    });
}

#[expect(clippy::too_many_lines, reason = "one card: a flat list of switches")]
fn messages_card(
    ui: &mut Ui,
    prefs: &mut AppPrefs,
    state: &State,
    actions: &mut Vec<DialogAction>,
) {
    card(ui, t("settings.messages"), |ui| {
        switch::setting(
            ui,
            &mut prefs.show_typing,
            t("settings.show_typing"),
            Some(t("settings.show_typing_hint")),
            true,
        );
        switch::setting(
            ui,
            &mut prefs.react_button,
            t("settings.react_button"),
            None,
            true,
        );
        switch::setting(
            ui,
            &mut prefs.double_click_reply,
            t("settings.double_click_reply"),
            None,
            true,
        );
        switch::setting(
            ui,
            &mut prefs.suggest_mentions,
            t("settings.suggest_mentions"),
            Some(t("settings.suggest_mentions_hint")),
            true,
        );
        switch::setting(
            ui,
            &mut prefs.chat.enter_sends,
            t("settings.enter_sends"),
            Some(t("settings.enter_sends_hint")),
            true,
        );
        switch::setting(
            ui,
            &mut prefs.chat.play_voices_in_sequence,
            t("settings.voice_sequence"),
            None,
            true,
        );
        switch::setting(
            ui,
            &mut prefs.chat.auto_voice_text,
            t("settings.auto_voice_text"),
            Some(t("settings.auto_voice_text_hint")),
            true,
        );
        switch::setting(
            ui,
            &mut prefs.chat.open_at_last_seen,
            t("settings.open_at_last_seen"),
            Some(t("settings.open_at_last_seen_hint")),
            true,
        );
        #[cfg(not(target_arch = "wasm32"))]
        switch::setting(
            ui,
            &mut prefs.chat.detect_qr,
            t("settings.detect_qr"),
            None,
            true,
        );
        // Only with a text recognition engine; and while on, so that it can be turned off.
        if prefs.chat.photo_search || crate::ocr::engine(ui.ctx()).is_some() {
            switch::setting(
                ui,
                &mut prefs.chat.photo_search,
                t("ocr.search_setting"),
                Some(t("ocr.search_setting_hint")),
                true,
            );
            if prefs.chat.photo_search {
                photo_search_progress(ui);
            }
            // An engine without Vietnamese says so where the setting is.
            if let Some(words) =
                crate::ocr::engine(ui.ctx()).and_then(|e| crate::ocr::marks_note(e.info()))
            {
                crate::components::note::muted(ui, words);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        switch::setting(
            ui,
            &mut prefs.chat.autoplay_videos,
            t("settings.autoplay_videos"),
            Some(t("settings.autoplay_videos_hint")),
            true,
        );
        switch::setting(
            ui,
            &mut prefs.chat.undo_delete,
            t("settings.undo_delete"),
            Some(t("settings.undo_delete_hint")),
            true,
        );
        switch::setting(
            ui,
            &mut prefs.chat.spellcheck,
            t("writing.set_spellcheck"),
            Some(t(
                if cfg!(any(
                    target_arch = "wasm32",
                    target_os = "android",
                    target_os = "windows"
                )) {
                    // No system dictionary to read there.
                    "writing.set_spellcheck_hint_vi"
                } else {
                    "writing.set_spellcheck_hint"
                },
            )),
            true,
        );
        switch::setting(
            ui,
            &mut prefs.chat.emoji_suggest,
            t("writing.set_emoji_suggest"),
            Some(t("writing.set_emoji_suggest_hint")),
            true,
        );
        switch::setting(
            ui,
            &mut prefs.chat.ask_mention_all,
            t("writing.set_ask_mention_all"),
            Some(t("writing.set_ask_mention_all_hint")),
            true,
        );
        switch::setting(
            ui,
            &mut prefs.chat.ask_many_files,
            t("writing.set_ask_many_files"),
            Some(t("writing.set_ask_many_files_hint")),
            true,
        );
        switch::setting(
            ui,
            &mut prefs.chat.ask_rare_file,
            t("writing.set_ask_rare_file"),
            Some(t("writing.set_ask_rare_file_hint")),
            true,
        );
        ui.label(t("settings.text_size"));
        let sizes: Vec<_> = (0u8..)
            .zip(crate::chat_prefs::TEXT_SIZES)
            .map(|(size, (key, _))| (size, t(key)))
            .collect();
        radio::show(ui, "text-size", &sizes, &mut prefs.chat.text_size);
        // Like the PC, not offered in the dark theme, which has no picture behind messages.
        let light = !ui.visuals().dark_mode;
        switch::setting(
            ui,
            &mut prefs.avatar_background,
            t("settings.avatar_background"),
            Some(t("settings.avatar_background_hint")),
            light,
        );
        switch::setting(
            ui,
            &mut prefs.pictures_from_anywhere,
            t("settings.foreign_pictures"),
            Some(t("settings.foreign_pictures_hint")),
            true,
        );
        let mut folded = !state.organizer().media_box_off;
        if switch::setting(
            ui,
            &mut folded,
            t("mediabox.setting"),
            Some(t("mediabox.setting_hint")),
            state.account().is_some(),
        )
        .changed()
        {
            actions.push(DialogAction::MediaBox(folded));
        }
        // Stored on the account, not on this computer (`archived_chat_status`).
        let mut on = state.privacy().separate_tabs();
        if switch::setting(
            ui,
            &mut on,
            t("settings.separate_tabs"),
            Some(t("settings.separate_tabs_hint")),
            state.privacy().loaded(),
        )
        .changed()
        {
            actions.push(DialogAction::PrivacySet(
                PrivacyKey::ArchivedChatStatus,
                on.into(),
            ));
        }
    });
}

/// "Lock zalor with the screen": only Linux follows the desktop's lock (logind, the screen saver
/// service). Where neither is there, the row says so and stays off.
fn lock_with_screen_row(ui: &mut Ui, prefs: &mut AppPrefs, watched: bool) {
    if cfg!(target_os = "linux") {
        if !watched {
            let hint = Some(t("sec_fp.no_screen_lock"));
            switch::setting(ui, &mut false, t("applock.with_screen"), hint, false);
            return;
        }
        switch::setting(
            ui,
            &mut prefs.lock_with_screen,
            t("applock.with_screen"),
            Some(t("applock.with_screen_hint")),
            true,
        );
    }
}

/// "Lock after a time without use"; suggested where nothing tells zalor that the screen locked.
fn idle_row(ui: &mut Ui, prefs: &mut AppPrefs, screen_watched: bool) {
    let label = t("sec_idle.title");
    section::setting(ui, label, None, LANGUAGE_WIDTH, |ui| {
        let options = CHOICES.map(|minutes| (minutes, t(idle_key(minutes))));
        Dropdown::new("zalor-idle-lock", label)
            .width(LANGUAGE_WIDTH)
            .show(ui, &options, &mut prefs.lock_after_idle);
    });
    note(ui, t("sec_idle.hint"));
    if !screen_watched && prefs.lock_after_idle == 0 {
        note(ui, t("sec_idle.suggest"));
    }
}

fn idle_key(minutes: u16) -> &'static str {
    match minutes {
        0 => "sec_idle.off",
        1 => "sec_idle.m1",
        5 => "sec_idle.m5",
        15 => "sec_idle.m15",
        30 => "sec_idle.m30",
        _ => "sec_idle.h1",
    }
}

/// "Zalo Lock" (`SET_SETTINGS_LOCK_ZALO`, `SET_SETTINGS_LOCK_CONTENT`): a row showing whether the
/// passcode is on; a click opens the dialog to set it, or to remove it while it is on.
fn zalo_lock_row(ui: &mut Ui, prefs: &AppPrefs, state: &State) {
    let Some(account) = state.account() else {
        return;
    };
    let on = prefs.app_lock.get(account.user_id.as_str()).is_some();
    ui.add_space(space::S);
    let row = ListRow::new(Id::NULL.with("zalor-app-lock-row"), t("applock.row"))
        .note(Some(t(if on { "applock.on" } else { "applock.off" })));
    if row.show(ui).clicked() {
        crate::app_lock_ui::request(ui.ctx(), crate::app_lock_ui::Request::Manage);
    }
    note(
        ui,
        &tf(
            "applock.row_hint",
            &[("key", crate::app_lock_ui::cmd_name(ui.ctx()))],
        ),
    );
    // Linux closes its notifications when zalor locks; these systems give no way to.
    if cfg!(any(windows, target_os = "macos")) {
        note(ui, t("applock.notices_stay"));
    }
    if on {
        phone_lock_rows(ui, account.user_id.as_str());
    }
}

/// What a phone adds to the app lock: the finger or face, and the screen kept private.
fn phone_lock_rows(ui: &mut Ui, user: &str) {
    let Some(device) = crate::platform::device::device() else {
        return;
    };
    let state = device.biometric(user);
    if state != Biometric::Unavailable {
        let mut unlock = state == Biometric::On;
        let hint = if state == Biometric::Changed {
            "applock.biometric_changed"
        } else {
            "applock.biometric_hint"
        };
        switch::setting(ui, &mut unlock, t("applock.biometric"), Some(t(hint)), true);
        if unlock != (state == Biometric::On) {
            device.set_biometric(user, unlock);
        }
    }
    let mut hidden = device.hides_screen();
    let was = hidden;
    switch::setting(
        ui,
        &mut hidden,
        t("applock.hide_screen"),
        Some(t("applock.hide_screen_hint")),
        true,
    );
    if hidden != was {
        device.set_hides_screen(hidden);
    }
}

// ---- notifications ---------------------------------------------------------------------------

/// How far the reading of photos for search is, and its pause.
fn photo_search_progress(ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let (left, looking) = crate::ocr::index::left(&ctx);
    let paused = crate::ocr::index::paused(&ctx);
    let words = if paused {
        t("ocr.search_paused").to_owned()
    } else if left > 0 || looking {
        tf("ocr.search_left", &[("n", &left.to_string())])
    } else {
        t("ocr.search_idle").to_owned()
    };
    crate::components::note::muted(ui, words);
    let label = if paused {
        "ocr.search_resume"
    } else {
        "ocr.search_pause"
    };
    if crate::components::button::Button::text(t(label))
        .show(ui)
        .clicked()
    {
        crate::ocr::index::set_paused(&ctx, !paused);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod screen_lock_tests {
    use super::*;

    fn painted(watched: bool) -> String {
        crate::i18n::set_language(crate::i18n::Lang::En);
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut prefs = AppPrefs::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 400.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            lock_with_screen_row(ui, &mut prefs, watched);
        });
        output.textures_delta.clear();
        assert!(prefs.lock_with_screen, "the stored choice is left alone");
        let texts = output.shapes.iter().filter_map(|c| match &c.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
            _ => None,
        });
        texts.collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn the_row_says_when_the_screens_lock_cannot_be_seen() {
        assert!(painted(true).contains(t("applock.with_screen_hint")));
        assert!(painted(false).contains("can't tell when this desktop locks"));
    }
}
