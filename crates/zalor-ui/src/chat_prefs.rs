//! Chat settings the composer and the message log read, set from the app's preferences every
//! frame: "Enter to send" and the floating react button; and the sticker suggestion strip's
//! "turn off" on its way back to the preferences.

use egui::{Context, Id};

#[derive(Clone, Copy, Debug)]
struct Prefs {
    enter_to_send: bool,
    react_button: bool,
}

fn id() -> Id {
    Id::unique("zalor-chat-prefs")
}

fn off_id() -> Id {
    Id::unique("zalor-chat-suggest-off")
}

pub(crate) fn set(ctx: &Context, enter_to_send: bool, react_button: bool) {
    ctx.data_mut(|d| {
        d.insert_temp(
            id(),
            Prefs {
                enter_to_send,
                react_button,
            },
        );
    });
}

fn get(ctx: &Context) -> Prefs {
    ctx.data(|d| d.get_temp(id())).unwrap_or(Prefs {
        enter_to_send: true,
        react_button: true,
    })
}

/// Whether Enter sends (otherwise it starts a new line and Ctrl+Enter sends).
pub(crate) fn enter_to_send(ctx: &Context) -> bool {
    get(ctx).enter_to_send
}

pub(crate) fn react_button(ctx: &Context) -> bool {
    get(ctx).react_button
}

pub(crate) fn turn_off_suggestions(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(off_id(), true));
}

pub(crate) fn take_suggestions_off(ctx: &Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(off_id()))
        .unwrap_or(false)
}
