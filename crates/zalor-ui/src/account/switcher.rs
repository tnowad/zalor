//! The other accounts on this computer as rows: in the account dialog (the rail's avatar, on
//! phones the bottom bar's), under the sign-in card and on the expired-session prompt
//! (docs/accounts.md).

use egui::{Id, RichText, Ui};
use zalor_model::{AccountsCommand, State};

use crate::components::button::Button;
use crate::components::list_row::ListRow;
use crate::i18n::t;
use crate::tokens::{space, text};
use crate::{avatar, theme};

const AVATAR: f32 = 40.0;

/// Where the rows are shown.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// The account dialog: removing too, and adding.
    Dialog,
    /// Under the sign-in card or on a prompt: switching only.
    Plain,
}

/// Draws the rows; returns what was asked. Nothing is drawn without other accounts except the
/// dialog's "Add account".
pub(crate) fn show(ui: &mut Ui, state: &State, place: Place) -> Option<AccountsCommand> {
    let mut asked = None;
    let others = state.other_accounts();
    if others.is_empty() && place == Place::Plain {
        return None;
    }
    // A call is this account's, and so is a message on its way: they end first.
    let in_call = state.call().is_some();
    let sending = state.sending();
    let free = !in_call && !sending;
    let p = theme::palette(ui);
    let caption = |ui: &mut Ui, words: &str| {
        ui.label(
            RichText::new(words)
                .size(text::CAPTION)
                .color(p.text_secondary),
        );
    };
    ui.spacing_mut().item_spacing.y = space::XS;
    if !others.is_empty() {
        ui.label(
            RichText::new(t("accounts.title"))
                .font(theme::semibold(text::SUBTITLE))
                .color(p.text),
        );
    }
    // Why the buttons below are off, next to them: the dialog scrolls.
    if !free {
        let why = if in_call {
            "accounts.in_call"
        } else {
            "accounts.sending"
        };
        caption(ui, t(why));
    }
    for other in others {
        let id = other.user_id.as_str();
        let name = if other.display_name.is_empty() {
            id
        } else {
            &other.display_name
        };
        let picture = |ui: &Ui, center| {
            avatar::show(
                ui,
                state,
                center,
                AVATAR,
                (name, id),
                other.avatar_url.as_deref(),
            );
        };
        ListRow::new(Id::NULL.with(("zalor-account-row", id)), name)
            .avatar_sized(AVATAR, &picture)
            .passive()
            .stack_trailing()
            .show_with(ui, |ui| {
                if Button::secondary(t("accounts.switch"))
                    .enabled(free)
                    .show(ui)
                    .clicked()
                {
                    asked = Some(AccountsCommand::Switch(other.user_id.clone()));
                }
            });
        // Under the row: large text has no room for two buttons beside each other.
        if place == Place::Dialog && Button::text(t("accounts.remove")).show(ui).clicked() {
            asked = Some(AccountsCommand::Remove(other.user_id.clone()));
        }
    }
    if place == Place::Dialog {
        if Button::secondary(t("accounts.add"))
            .enabled(free)
            .full_width()
            .show(ui)
            .clicked()
        {
            asked = Some(AccountsCommand::Add);
        }
        if !others.is_empty() {
            caption(ui, t("accounts.receive_note"));
        }
    }
    asked
}
