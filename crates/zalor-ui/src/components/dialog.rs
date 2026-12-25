//! The button row at the foot of a modal, and the confirmation dialog built on it.

use egui::{Align, Color32, Context, Frame, Layout, Margin, Ui, vec2};

use crate::components::button::{Button, ButtonKind};
use crate::i18n::t;
use crate::tokens::{pad, size, space, text};
use crate::{input_mode, modal, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Confirm,
    Cancel,
}

/// Cancel and the main action, at the right.
#[must_use = "a footer does nothing until shown"]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches of the builder"
)]
pub struct Footer<'a> {
    confirm: &'a str,
    kind: ButtonKind,
    enabled: bool,
    busy: bool,
    cancel: Option<&'a str>,
    without_cancel: bool,
    note: Option<&'a str>,
    more: &'a [&'a str],
    flush: bool,
    #[cfg(test)]
    origin: &'static std::panic::Location<'static>,
}

impl<'a> Footer<'a> {
    #[cfg_attr(test, track_caller)]
    pub fn new(confirm: &'a str) -> Self {
        Self {
            #[cfg(test)]
            origin: std::panic::Location::caller(),
            confirm,
            kind: ButtonKind::Primary,
            enabled: true,
            busy: false,
            cancel: None,
            without_cancel: false,
            note: None,
            more: &[],
            flush: false,
        }
    }

    /// The action removes or destroys something.
    pub fn danger(mut self) -> Self {
        self.kind = ButtonKind::Danger;
        self
    }

    /// False while the form is incomplete.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The action is running: a spinner, and no second press.
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    /// Only the action: closing the dialog is the way out.
    pub fn without_cancel(mut self) -> Self {
        self.without_cancel = true;
        self
    }

    /// A short grey line beside the buttons ("2 selected").
    pub fn note(mut self, note: &'a str) -> Self {
        self.note = Some(note);
        self
    }

    /// Other actions, between the main one and Cancel; [`Footer::show_more`] says which was
    /// pressed.
    pub fn more(mut self, labels: &'a [&'a str]) -> Self {
        self.more = labels;
        self
    }

    /// No side margin: the body it is in has one already.
    pub fn flush(mut self) -> Self {
        self.flush = true;
        self
    }

    /// Words the other button differently from "Cancel" ("No", "Stay").
    pub fn cancel_label(mut self, label: &'a str) -> Self {
        self.cancel = Some(label);
        self
    }

    pub fn show(self, ui: &mut Ui) -> Option<Choice> {
        self.show_more(ui).0
    }

    /// [`Footer::show`], with the index of the [`Footer::more`] button pressed.
    pub fn show_more(self, ui: &mut Ui) -> (Option<Choice>, Option<usize>) {
        let mut choice = None;
        let mut pressed = None;
        let height = input_mode::target(ui.ctx(), size::BUTTON);
        // Enter never removes anything.
        let submitted = crate::components::text_field::take_submit(ui.ctx());
        if submitted && self.enabled && !self.busy && self.kind == ButtonKind::Primary {
            choice = Some(Choice::Confirm);
        }
        Frame::new()
            .inner_margin(Margin::symmetric(if self.flush { 0 } else { pad::XL }, 0))
            .show(ui, |ui| {
                if self.fits_one_row(ui) {
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), height),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = space::M;
                            self.confirm_button(ui, false, &mut choice);
                            self.more_buttons(ui, false, &mut pressed);
                            if !self.without_cancel {
                                cancel_button(ui, self.cancel_text(), false, &mut choice);
                            }
                            if self.busy {
                                ui.spinner();
                            }
                            self.note_label(ui);
                        },
                    );
                } else {
                    // Labels too long for the width: one button a line, each wrapping.
                    ui.vertical_centered(|ui| {
                        ui.spacing_mut().item_spacing.y = space::M;
                        if self.busy {
                            ui.spinner();
                        }
                        self.confirm_button(ui, true, &mut choice);
                        self.more_buttons(ui, true, &mut pressed);
                        if !self.without_cancel {
                            cancel_button(ui, self.cancel_text(), true, &mut choice);
                        }
                        self.note_label(ui);
                    });
                }
            });
        (choice, pressed)
    }

    fn more_buttons(&self, ui: &mut Ui, full: bool, pressed: &mut Option<usize>) {
        for (index, label) in self.more.iter().enumerate() {
            let mut button = Button::secondary(label);
            if full {
                button = button.full_width();
            }
            if ui.add(button).clicked() {
                *pressed = Some(index);
            }
        }
    }

    fn fits_one_row(&self, ui: &Ui) -> bool {
        let padding = 2.0 * ui.spacing().button_padding.x;
        let width = |label: &str| {
            let font = theme::semibold(text::SMALL);
            let galley = ui
                .painter()
                .layout_no_wrap(label.to_owned(), font, Color32::PLACEHOLDER);
            (galley.size().x + padding).max(size::BUTTON_MIN_WIDTH)
        };
        let spinner = if self.busy {
            ui.spacing().interact_size.y + space::M
        } else {
            0.0
        };
        let cancel = if self.without_cancel {
            0.0
        } else {
            space::M + width(self.cancel_text())
        };
        let note = self.note.map_or(0.0, |note| {
            let galley = ui.painter().layout_no_wrap(
                note.to_owned(),
                theme::regular(text::SMALL),
                Color32::PLACEHOLDER,
            );
            space::M + galley.size().x
        });
        let more: f32 = self.more.iter().map(|l| space::M + width(l)).sum();
        width(self.confirm) + more + cancel + note + spinner <= ui.available_width()
    }

    fn note_label(&self, ui: &mut Ui) {
        if let Some(note) = self.note {
            let color = theme::palette(ui).text_secondary;
            ui.label(
                egui::RichText::new(note)
                    .font(theme::regular(text::SMALL))
                    .color(color),
            );
        }
    }

    fn cancel_text(&self) -> &'a str {
        self.cancel.unwrap_or_else(|| t("common.cancel"))
    }

    fn confirm_button(&self, ui: &mut Ui, full: bool, choice: &mut Option<Choice>) {
        let mut button = Button::new(self.kind, self.confirm).enabled(self.enabled && !self.busy);
        #[cfg(test)]
        {
            button.origin = (self.origin, true);
        }
        if full {
            button = button.full_width();
        }
        if ui.add(button).clicked() {
            *choice = Some(Choice::Confirm);
        }
    }
}

fn cancel_button(ui: &mut Ui, label: &str, full: bool, choice: &mut Option<Choice>) {
    let mut button = Button::secondary(label);
    if full {
        button = button.full_width();
    }
    if ui.add(button).clicked() {
        *choice = Some(Choice::Cancel);
    }
}

/// The padded body of a modal that draws its own buttons.
pub fn body<T>(ui: &mut Ui, contents: impl FnOnce(&mut Ui) -> T) -> T {
    Frame::new()
        .inner_margin(Margin::symmetric(pad::XL, pad::L))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            crate::components::touch_rows(ui);
            contents(ui)
        })
        .inner
}

/// A closable modal with a body and a [`Footer`].
#[must_use = "a dialog does nothing until shown"]
pub struct ConfirmDialog<'a> {
    id: &'a str,
    title: &'a str,
    width: f32,
    footer: Footer<'a>,
    note: Option<&'a str>,
}

impl<'a> ConfirmDialog<'a> {
    #[cfg_attr(test, track_caller)]
    pub fn new(id: &'a str, title: &'a str, confirm: &'a str) -> Self {
        Self {
            id,
            title,
            width: 400.0,
            footer: Footer::new(confirm),
            note: None,
        }
    }

    /// A line kept in view right above the buttons: why the confirm button is off.
    pub fn note(mut self, note: Option<&'a str>) -> Self {
        self.note = note;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn danger(mut self) -> Self {
        self.footer = self.footer.danger();
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.footer = self.footer.enabled(enabled);
        self
    }

    pub fn busy(mut self, busy: bool) -> Self {
        self.footer = self.footer.busy(busy);
        self
    }

    /// [`Footer::cancel_label`].
    pub fn cancel_label(mut self, label: &'a str) -> Self {
        self.footer = self.footer.cancel_label(label);
        self
    }

    /// Returns the choice (the close button, Escape and the scrim are [`Choice::Cancel`]) and
    /// what `body` returned. The body is already padded.
    pub fn show<T>(self, ctx: &Context, body: impl FnOnce(&mut Ui) -> T) -> (Option<Choice>, T) {
        let Self {
            id,
            title,
            width,
            footer,
            note,
        } = self;
        let mut choice = None;
        let (inner, closed) = modal::show_pinned(
            ctx,
            id,
            title,
            width,
            true,
            |ui, _| {
                ui.add_space(space::L);
                let inner = Frame::new()
                    .inner_margin(Margin::symmetric(pad::XL, 0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        body(ui)
                    })
                    .inner;
                // With the footer's own gap, the room a confirmation has above its buttons.
                ui.add_space(space::S);
                inner
            },
            |ui| {
                if let Some(note) = note {
                    Frame::new()
                        .inner_margin(Margin::symmetric(pad::XL, 0))
                        .show(ui, |ui| ui.add(egui::Label::new(note).wrap()));
                }
                choice = footer.show(ui);
            },
        );
        (choice.or(closed.then_some(Choice::Cancel)), inner)
    }
}
