//! One choice out of a few, all of them in view. Long or cramped lists are a
//! [`crate::components::dropdown::Dropdown`].

use egui::{Id, Response, Ui};

use super::checkbox::Mark;
use crate::tokens::text;

/// One radio button; [`show`] is a whole group.
#[must_use = "a radio button does nothing until shown"]
pub struct Radio<'a> {
    id: Id,
    selected: bool,
    label: &'a str,
    enabled: bool,
    text_size: f32,
}

impl<'a> Radio<'a> {
    pub fn new(id: Id, selected: bool, label: &'a str) -> Self {
        Self {
            id,
            selected,
            label,
            enabled: true,
            text_size: text::BODY,
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The label's font size, for a choice that previews a size.
    pub fn text_size(mut self, size: f32) -> Self {
        self.text_size = size;
        self
    }

    /// The circle and its label, as wide as they are.
    pub fn show(self, ui: &mut Ui) -> Response {
        self.into_mark().show(ui, None, false)
    }

    /// A line across the width, with `hint` under the label. The whole line is the target.
    pub fn show_row(self, ui: &mut Ui, hint: Option<&str>) -> Response {
        self.into_mark().show(ui, hint, true)
    }

    fn into_mark(self) -> Mark<'a> {
        Mark {
            id: self.id,
            on: self.selected,
            label: self.label,
            enabled: self.enabled,
            hide_label: false,
            round: true,
            text_size: self.text_size,
        }
    }
}

/// A column of radio buttons, one a line. Sets `current` and returns true when another option
/// is chosen. `id` must be unique among the groups on screen.
pub fn show<T: Clone + PartialEq, L: AsRef<str>>(
    ui: &mut Ui,
    id: &str,
    options: &[(T, L)],
    current: &mut T,
) -> bool {
    let mut changed = false;
    for (i, (value, label)) in options.iter().enumerate() {
        let selected = current == value;
        let id = ui.scope_id().with((id, i));
        if Radio::new(id, selected, label.as_ref())
            .show_row(ui, None)
            .clicked()
            && !selected
        {
            *current = value.clone();
            changed = true;
        }
    }
    changed
}
