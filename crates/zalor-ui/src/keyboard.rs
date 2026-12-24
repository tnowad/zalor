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
    /// A query: no forced capitals or autocorrect, and a Search key.
    Search = 2,
    /// Codes, links and the like: no capitals, autocorrect or suggestions.
    Code = 3,
    /// Digits. In a password field, a numeric PIN.
    Number = 4,
    Phone = 5,
    /// `dd/mm/yyyy`.
    Date = 6,
    /// `HH:MM`.
    Time = 7,
}

/// Says what the `TextEdit` behind `response` takes. It holds for this pass only: say it each
/// time the field is added.
pub(crate) fn set(response: &Response, kind: Kind) {
    let pass = response.ctx.cumulative_pass_nr();
    response
        .ctx
        .data_mut(|d| d.insert_temp(response.id, (pass, kind)));
}

/// What was said of the widget `id` in this pass. An automatic id passes from one field to
/// another (a code, then a password), so what an earlier pass said does not count.
#[cfg(any(target_os = "android", test))]
pub(crate) fn of(ctx: &egui::Context, id: egui::Id) -> Kind {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<(u64, Kind)>(id))
        .filter(|(said, _)| *said == pass)
        .map_or(Kind::Text, |(_, kind)| kind)
}
