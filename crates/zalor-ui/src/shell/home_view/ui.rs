//! The screens' side of the phone's home screen: the pin rows of a chat's info and the
//! settings.

use egui::{Id, Ui};
use zalor_model::{ConvId, State};

use super::{Options, PinKind, Request, Tile, options, request};
use crate::components::button::Button;
use crate::components::list_row::ListRow;
use crate::components::{note, switch};
use crate::i18n::{t, tf};
use crate::icons;

fn row(ui: &mut Ui, icon: &str, label: &str) -> bool {
    ListRow::new(Id::unique(("home-row", label)), label)
        .icon(icon)
        .show(ui)
        .clicked()
}

fn ask_phone(ui: &Ui, what: Request) {
    request(what);
    // The request is carried out at the start of the next frame.
    ui.ctx().request_repaint();
}

/// The rows of a chat's info page. Nothing for a chat that may not be named outside the app.
pub fn pin_rows(ui: &mut Ui, state: &State, conv: &ConvId) {
    let Some(options) = options() else {
        return;
    };
    if state.conversation(conv).is_none() || !state.hidden_known() || state.is_hidden(conv) {
        return;
    }
    if options.locked {
        note::muted(ui, t("home.pin_locked"));
        return;
    }
    let pin = |ui: &mut Ui, icon, key, kind| {
        if row(ui, icon, t(key)) {
            ask_phone(
                ui,
                Request::Pin {
                    conv: conv.clone(),
                    kind,
                },
            );
        }
    };
    if options.pin_widgets {
        pin(ui, icons::USERS, "home.pin_widget", PinKind::Widget);
    }
    if options.pin_shortcuts {
        pin(ui, icons::LINK, "home.pin_chat", PinKind::Chat);
    }
    if !options.pin_widgets && !options.pin_shortcuts {
        note::muted(ui, t("home.cannot_pin"));
    }
}

/// The home screen card of the Notifications settings.
pub fn settings_rows(ui: &mut Ui) {
    let Some(Options {
        message_text,
        snooze_until,
        pin_widgets,
        add_tiles,
        locked,
        ..
    }) = options()
    else {
        return;
    };
    let mut on = message_text;
    switch::setting(
        ui,
        &mut on,
        t("home.message_text"),
        Some(t(if locked {
            "home.message_text_locked"
        } else {
            "home.message_text_hint"
        })),
        !locked,
    );
    if on != message_text {
        ask_phone(ui, Request::MessageText(on));
    }
    if pin_widgets
        && Button::secondary(t("home.add_list_widget"))
            .show(ui)
            .clicked()
    {
        ask_phone(ui, Request::PinList);
    }
    if add_tiles {
        if Button::secondary(t("home.add_mute_tile"))
            .show(ui)
            .clicked()
        {
            ask_phone(ui, Request::AddTile(Tile::Mute));
        }
        if Button::secondary(t("home.add_status_tile"))
            .show(ui)
            .clicked()
        {
            ask_phone(ui, Request::AddTile(Tile::Status));
        }
    }
    let now = crate::time_fmt::now().millis();
    if snooze_until > now {
        let until = crate::time_fmt::clock(zalor_model::Timestamp::from_millis(snooze_until));
        note::muted(ui, tf("home.muted_until", &[("t", &until)]));
        if Button::secondary(t("home.unmute")).show(ui).clicked() {
            ask_phone(ui, Request::Unmute);
        }
    }
}
