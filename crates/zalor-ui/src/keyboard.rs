//! What a text field takes, for the Android soft keyboard (`ime_bridge`). Elsewhere it has no
//! effect. A field that says nothing gets an ordinary text keyboard; passwords are known from
//! egui and need no hint.

use egui::Response;

/// The discriminants are the numbers `ImeView.java` knows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Sentences; Return is the Enter key, which submits a single-line field.
    #[default]
    Text = 0,
    /// The message composer: the soft keyboard's Return starts a new line and never sends.
    Message = 1,
}

/// Says what the `TextEdit` behind `response` takes.
pub(crate) fn set(response: &Response, kind: Kind) {
    response.ctx.data_mut(|d| d.insert_temp(response.id, kind));
}

/// What was last said of the widget `id`.
#[cfg(any(target_os = "android", test))]
pub(crate) fn of(ctx: &egui::Context, id: egui::Id) -> Kind {
    ctx.data(|d| d.get_temp(id)).unwrap_or_default()
}
