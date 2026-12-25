//! Two one-line hints, each in the place it is about. A hint is marked as seen when it is first
//! drawn, so it is there for one run of the app; it can be closed, and nothing waits for that.

use std::path::{Path, PathBuf};

use egui::{Id, Ui};

use super::{read_in, save_in};
use crate::components::icon_button::IconButton;
use crate::components::note;
use crate::i18n::t;
use crate::tokens::{pad, size};
use crate::{icons, input_mode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hint {
    /// Over the chat list.
    ChatList,
    /// Over the messages.
    Message,
}

impl Hint {
    const ALL: [Self; 2] = [Self::ChatList, Self::Message];

    fn mark(self) -> &'static str {
        match self {
            Self::ChatList => "hint-chats",
            Self::Message => "hint-message",
        }
    }

    /// Said with the gesture of what is in use.
    fn words(self, touch: bool) -> &'static str {
        match (self, touch) {
            (Self::ChatList, false) => t("words.hint_chats"),
            (Self::ChatList, true) => t("words.hint_chats_touch"),
            (Self::Message, false) => t("words.hint_message"),
            (Self::Message, true) => t("words.hint_message_touch"),
        }
    }
}

#[derive(Clone)]
struct Open {
    dir: PathBuf,
    noted: bool,
}

fn id(hint: Hint) -> Id {
    Id::unique(("zalor-hint", hint.mark()))
}

/// Readies the hints that `dir` does not hold as seen.
pub(crate) fn arm(ctx: &egui::Context, dir: &Path) {
    for hint in Hint::ALL {
        if read_in(dir, hint.mark()).is_none() {
            let open = Open {
                dir: dir.to_owned(),
                noted: false,
            };
            ctx.data_mut(|d| d.insert_temp(id(hint), open));
        }
    }
}

/// Whether [`show`] would draw something.
pub(crate) fn armed(ctx: &egui::Context, hint: Hint) -> bool {
    ctx.data(|d| d.get_temp::<Open>(id(hint))).is_some()
}

pub(crate) fn show(ui: &mut Ui, hint: Hint) {
    let Some(mut open) = ui.ctx().data(|d| d.get_temp::<Open>(id(hint))) else {
        return;
    };
    if !open.noted {
        save_in(&open.dir, hint.mark(), "1");
        open.noted = true;
        ui.ctx().data_mut(|d| d.insert_temp(id(hint), open));
    }
    let words = hint.words(input_mode::is_touch(ui.ctx()));
    let closed = egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(pad::M, pad::XS))
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                // The words wrap in what the button leaves them.
                let button = input_mode::target(ui.ctx(), size::ICON_LARGE);
                let width = ui.available_width() - button - ui.spacing().item_spacing.x;
                ui.vertical(|ui| {
                    ui.set_width(width);
                    note::muted(ui, words);
                });
                IconButton::new(icons::X, t("common.dismiss"))
                    .show(ui)
                    .clicked()
            })
            .inner
        })
        .inner;
    if closed {
        ui.ctx().data_mut(|d| d.remove::<Open>(id(hint)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn a_hint_is_there_once_and_fits() {
        let dir = tempfile::tempdir().expect("a folder");
        for hint in Hint::ALL {
            fits_a_finger(hint.mark(), |ui| {
                // Every size is a new window, as of a run that has not seen it.
                if !armed(ui.ctx(), hint) {
                    std::fs::remove_file(dir.path().join(hint.mark())).ok();
                    arm(ui.ctx(), dir.path());
                }
                show(ui, hint);
            });
            // Seen: the next run does not ready it again.
            let ctx = egui::Context::default();
            arm(&ctx, dir.path());
            assert!(!armed(&ctx, hint));
        }
    }
}
