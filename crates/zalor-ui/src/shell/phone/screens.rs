//! The few things of [`super`] that are drawn: buttons on a person's profile and the setting
//! for the system's file picker.

use egui::Ui;
use zalor_model::{State, UserId};

use crate::components::button::Button;
use crate::i18n::t;
use crate::platform::Notice;

/// Said where it was asked: in a bubble, head or chat window, in that one too.
fn no_app(ctx: &egui::Context) {
    crate::platform::deliver_notice(crate::host::surface_chat(ctx), Notice::NoApp);
}

/// On the profile of someone else: save them to the phone, pin a shortcut to call them.
pub(crate) fn profile_buttons(
    ui: &mut Ui,
    state: &State,
    user: &UserId,
    name: &str,
    phone: Option<&str>,
) {
    let Some(this) = super::PHONE.get() else {
        return;
    };
    if Button::secondary(t("phone.add_contact")).show(ui).clicked()
        && !this.bridge.add_contact(name, phone.unwrap_or_default())
    {
        no_app(ui.ctx());
    }
    let passcode = this.documents.blocked();
    if let Some(conv) = state.direct_conversation(user)
        && let Some(account) = state.account()
        && !passcode
        && crate::app::may_call(state, conv)
        && Button::secondary(t("phone.pin_call")).show(ui).clicked()
        && !this
            .bridge
            .pin_call(account.user_id.as_str(), conv.as_str(), name)
    {
        no_app(ui.ctx());
    }
}

/// The setting that offers downloads to the system's file picker.
pub(crate) fn documents_setting(ui: &mut Ui) {
    let Some(this) = super::PHONE.get() else {
        return;
    };
    let blocked = this.documents.blocked();
    let mut on = this.documents.enabled();
    let changed = crate::components::switch::setting(
        ui,
        &mut on,
        t("phone.documents"),
        Some(t(if blocked {
            "phone.documents_passcode"
        } else {
            "phone.documents_hint"
        })),
        !blocked,
    )
    .changed();
    if changed {
        this.documents.set_enabled(on);
        ui.ctx().request_repaint();
    }
}
