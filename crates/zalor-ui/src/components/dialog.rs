//! The button row at the foot of a modal, and the confirmation dialog built on it.

use egui::{Align, Context, Frame, Layout, Margin, Ui, vec2};

use crate::components::button::{Button, ButtonKind};
use crate::i18n::t;
use crate::tokens::{size, space};
use crate::{input_mode, modal};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Confirm,
    Cancel,
}

/// Cancel and the main action, at the right.
#[must_use = "a footer does nothing until shown"]
pub struct Footer<'a> {
    confirm: &'a str,
    kind: ButtonKind,
    enabled: bool,
    busy: bool,
}

impl<'a> Footer<'a> {
    pub fn new(confirm: &'a str) -> Self {
        Self {
            confirm,
            kind: ButtonKind::Primary,
            enabled: true,
            busy: false,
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

    pub fn show(self, ui: &mut Ui) -> Option<Choice> {
        let mut choice = None;
        let height = input_mode::target(ui.ctx(), size::BUTTON);
        Frame::new()
            .inner_margin(Margin::symmetric(16, 0))
            .show(ui, |ui| {
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), height),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = space::M;
                        let confirm = Button::new(self.kind, self.confirm)
                            .enabled(self.enabled && !self.busy);
                        if ui.add(confirm).clicked() {
                            choice = Some(Choice::Confirm);
                        }
                        if ui.add(Button::secondary(t("common.cancel"))).clicked() {
                            choice = Some(Choice::Cancel);
                        }
                        if self.busy {
                            ui.spinner();
                        }
                    },
                );
            });
        choice
    }
}

/// A closable modal with a body and a [`Footer`].
#[must_use = "a dialog does nothing until shown"]
pub struct ConfirmDialog<'a> {
    id: &'a str,
    title: &'a str,
    width: f32,
    footer: Footer<'a>,
}

impl<'a> ConfirmDialog<'a> {
    pub fn new(id: &'a str, title: &'a str, confirm: &'a str) -> Self {
        Self {
            id,
            title,
            width: 400.0,
            footer: Footer::new(confirm),
        }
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

    /// Returns the choice (the close button, Escape and the scrim are [`Choice::Cancel`]) and
    /// what `body` returned. The body is already padded.
    pub fn show<T>(self, ctx: &Context, body: impl FnOnce(&mut Ui) -> T) -> (Option<Choice>, T) {
        let Self {
            id,
            title,
            width,
            footer,
        } = self;
        let ((choice, inner), closed) = modal::show(ctx, id, title, width, true, |ui| {
            ui.add_space(space::L);
            let inner = Frame::new()
                .inner_margin(Margin::symmetric(16, 0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    body(ui)
                })
                .inner;
            ui.add_space(space::XL);
            let choice = footer.show(ui);
            ui.add_space(space::L);
            (choice, inner)
        });
        (choice.or(closed.then_some(Choice::Cancel)), inner)
    }
}
