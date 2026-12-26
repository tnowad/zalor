//! The rows of the settings and of a chat's info panel.

use egui::{Id, Ui};
use zalor_model::{ConvId, State};

use super::{handling, may_float};
use crate::components::button::Button;
use crate::components::list_row::ListRow;
use crate::components::{note, switch};
use crate::i18n::t;

/// The chat heads switch of the Notifications settings, with what is missing while the phone
/// does not let zalor draw over other apps. Nothing is asked while the switch is off.
pub(crate) fn settings_rows(ui: &mut Ui) {
    let Some((handling, status)) = handling().and_then(|h| Some((h, (h.status)()?))) else {
        return;
    };
    let mut on = status.gate.enabled;
    switch::setting(
        ui,
        &mut on,
        t("settings.chat_heads"),
        Some(t("settings.chat_heads_hint")),
        true,
    );
    if on != status.gate.enabled {
        (handling.set_enabled)(on);
    }
    if !on {
        return;
    }
    if status.gate.passcode {
        note::muted(ui, t("chat_heads.passcode"));
        return;
    }
    if !status.gate.permitted {
        note::error(ui, t("chat_heads.not_allowed"));
        note::muted(ui, t("chat_heads.allow_step"));
        if Button::primary(t("chat_heads.allow")).show(ui).clicked() {
            (handling.allow)();
        }
        if status.restricted_help {
            note::muted(ui, t("chat_heads.restricted_step"));
            if Button::secondary(t("chat_heads.app_info"))
                .show(ui)
                .clicked()
            {
                (handling.app_info)();
            }
        }
    }
    let mut direct = status.gate.direct;
    switch::setting(
        ui,
        &mut direct,
        t("settings.chat_heads_direct"),
        Some(t("settings.chat_heads_direct_hint")),
        true,
    );
    if direct != status.gate.direct {
        (handling.set_direct)(direct);
    }
    let mut collapse = status.collapse_on_screen_off;
    switch::setting(
        ui,
        &mut collapse,
        t("settings.chat_heads_collapse"),
        None,
        true,
    );
    if collapse != status.collapse_on_screen_off {
        (handling.set_collapse)(collapse);
    }
}

/// "Float as chat head" among a chat's actions, while chat heads are on and allowed.
pub(crate) fn float_row(ui: &mut Ui, state: &State, conv: &ConvId) {
    let Some((handling, status)) = handling().and_then(|h| Some((h, (h.status)()?))) else {
        return;
    };
    let gate = status.gate;
    if !gate.enabled || !gate.permitted || gate.passcode || !may_float(state, conv) {
        return;
    }
    let label = t("chat_heads.float");
    let row = ListRow::new(Id::unique("chat-head-row"), label).icon(crate::icons::USERS);
    if row.show(ui).clicked() {
        (handling.float)(conv);
        ui.ctx().request_repaint();
    }
}
