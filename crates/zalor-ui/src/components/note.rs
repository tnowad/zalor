//! A line of words that is not the content itself: what went wrong, or a remark beside it. Both
//! wrap.

use egui::{Label, Response, RichText, Ui};

use crate::theme;
use crate::tokens::text;

/// What went wrong, and if the words say so, what to do about it. Drawn under what it is about.
pub fn error(ui: &mut Ui, words: impl Into<String>) -> Response {
    let color = theme::palette(ui).error;
    let words = RichText::new(words)
        .size(crate::theme::scaled(text::SMALL))
        .color(color);
    ui.add(Label::new(words).wrap())
}

/// A remark in the secondary colour: a hint, a count, "nothing yet" inside a form. A list or
/// page with nothing in it has [`super::empty_state::EmptyState`].
pub fn muted(ui: &mut Ui, words: impl Into<String>) -> Response {
    let color = theme::palette(ui).text_secondary;
    ui.add(Label::new(RichText::new(words).color(color)).wrap())
}
