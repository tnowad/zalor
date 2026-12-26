//! The screens' side of the phone's home screen: the pin rows of a chat's info, the settings,
//! and the question a call shortcut asks.

use egui::{Context, Id, Ui};
use zalor_model::{ConvId, State};

use super::{Options, PinKind, Request, Tile, callable, options, request};
use crate::components::button::Button;
use crate::components::dialog::{Choice, ConfirmDialog};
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
    let Some(c) = state.conversation(conv) else {
        return;
    };
    if !state.hidden_known() || state.is_hidden(conv) {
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
        if callable(c) {
            pin(ui, icons::PHONE, "home.pin_call", PinKind::Call);
            pin(ui, icons::VIDEO_CAMERA, "home.pin_video", PinKind::Video);
        }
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

/// A call a shortcut asked for, not yet confirmed.
#[derive(Clone)]
struct Asked {
    account: String,
    conv: ConvId,
    video: bool,
}

fn asked_id() -> Id {
    Id::unique("home-call-ask")
}

/// A call shortcut was tapped: the question is shown by [`show_call_ask`].
pub fn ask_call(ctx: &Context, state: &State, conv: ConvId, video: bool) {
    let Some(account) = state.account() else {
        return;
    };
    let asked = Asked {
        account: account.user_id.as_str().to_owned(),
        conv,
        video,
    };
    ctx.data_mut(|d| d.insert_temp(asked_id(), asked));
}

/// Draws the question; the chat to call once the user says so. A chat that is hidden, gone or
/// another account's is never asked about.
pub fn show_call_ask(ctx: &Context, state: &State) -> Option<(ConvId, bool)> {
    let asked = ctx.data(|d| d.get_temp::<Asked>(asked_id()))?;
    let forget = || ctx.data_mut(|d| d.remove::<Asked>(asked_id()));
    let same = state
        .account()
        .is_some_and(|a| a.user_id.as_str() == asked.account);
    if !same {
        forget();
        return None;
    }
    // Whether it is hidden is not known yet: the question waits.
    if !state.hidden_known() {
        return None;
    }
    let chat = state
        .conversation(&asked.conv)
        .filter(|c| !state.is_hidden(&c.id) && callable(c));
    let Some(chat) = chat else {
        forget();
        return None;
    };
    let key = if asked.video {
        "home.ask_video_call"
    } else {
        "home.ask_call"
    };
    let title = tf(key, &[("name", &chat.name)]);
    let running = state.call().is_some();
    let (choice, ()) = ConfirmDialog::new(
        "home-call",
        &title,
        t(if asked.video {
            "conv.video_call"
        } else {
            "home.call"
        }),
    )
    .enabled(!running)
    .note(running.then(|| t("conv.call_running")))
    .show(ctx, |_| {});
    match choice {
        Some(Choice::Confirm) => {
            forget();
            Some((asked.conv, asked.video))
        }
        Some(Choice::Cancel) => {
            forget();
            None
        }
        _ => None,
    }
}
