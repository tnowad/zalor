//! What a list or tab shows when it has nothing: an optional large icon and centred text.

use egui::{RichText, Ui};

use crate::theme;
use crate::tokens::{size, space, text};

#[must_use = "does nothing until shown"]
pub struct EmptyState<'a> {
    message: &'a str,
    detail: Option<&'a str>,
    icon: Option<&'a str>,
    compact: bool,
}

impl<'a> EmptyState<'a> {
    pub fn new(message: &'a str) -> Self {
        Self {
            message,
            detail: None,
            icon: None,
            compact: false,
        }
    }

    /// A second line under the message.
    pub fn detail(mut self, detail: &'a str) -> Self {
        self.detail = Some(detail);
        self
    }

    pub fn icon(mut self, icon: &'a str) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Little room above: for a short section of a panel rather than a page.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    pub fn show(self, ui: &mut Ui) {
        let p = theme::palette(ui);
        ui.add_space(if self.compact {
            space::S
        } else if self.icon.is_some() {
            2.0 * space::XXL
        } else {
            space::XXL
        });
        ui.vertical_centered(|ui| {
            if let Some(icon) = self.icon {
                ui.label(
                    RichText::new(icon)
                        .font(theme::regular(size::ICON_EMPTY))
                        .color(p.text_secondary.gamma_multiply(0.5)),
                );
                ui.add_space(space::L);
            }
            for line in [Some(self.message), self.detail].into_iter().flatten() {
                ui.add(
                    egui::Label::new(
                        RichText::new(line)
                            .font(theme::regular(text::BODY))
                            .color(p.text_secondary),
                    )
                    .wrap(),
                );
            }
        });
        if self.compact {
            ui.add_space(space::M);
        }
    }
}
