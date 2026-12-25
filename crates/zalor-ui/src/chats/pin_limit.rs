//! The "Pin conversation" dialog shown instead of a pin past the account's limit (the original's
//! `POP_PINNED_CONVERSATION`): the tab's pinned conversations, each with Unpin, and "Pin" once
//! there is room.

use egui::{Context, ScrollArea};
use zalor_model::{ConvId, State};

use crate::chat_list_menu::ListIntent;
use crate::components::button::Button;
use crate::components::dialog::{Choice, Footer};
use crate::components::list_row::ListRow;
use crate::i18n::{t, tf};
use crate::tokens::{size, space};
use crate::{modal, special_chat};

#[derive(Default)]
pub struct PinLimitDialog {
    /// The conversation the user wants to pin.
    want: Option<ConvId>,
}

impl PinLimitDialog {
    pub fn open(&mut self, conv: ConvId) {
        self.want = Some(conv);
    }

    /// Shows the dialog when open and returns the pins and unpins asked for this frame.
    pub fn show(&mut self, ctx: &Context, state: &State) -> Option<ListIntent> {
        let want = self.want.clone()?;
        let Some(conv) = state.conversation(&want).filter(|c| !c.is_pinned()) else {
            self.want = None;
            return None;
        };
        let blocked = state.pin_blocked(&want);
        let mut intent = None;
        let mut cancelled = false;
        let ((), closed) = modal::show(ctx, "chat-pin-limit", t("list.pin"), 440.0, true, |ui| {
            ui.add_space(space::L);
            ui.horizontal(|ui| {
                ui.add_space(space::XL);
                ui.vertical(|ui| {
                    crate::modal::max_width(ui, 400.0);
                    if let Some((limit, pinned)) = &blocked {
                        ui.label(tf("list.pin_limit_max", &[("limit", &limit.to_string())]));
                        let count = pinned.len() - *limit as usize + 1;
                        ui.label(tf(
                            "list.pin_limit_unpin",
                            &[("name", &conv.name), ("count", &count.to_string())],
                        ));
                    } else {
                        ui.label(tf("list.pin_limit_ready", &[("name", &conv.name)]));
                    }
                });
            });
            ui.add_space(space::M);
            let mut pinned: Vec<_> = state
                .conversations()
                .filter(|c| c.tab == conv.tab && c.is_pinned() && !state.is_hidden(&c.id))
                .collect();
            pinned.sort_by_key(|c| std::cmp::Reverse(c.pin_ts));
            let height = ui.ctx().content_rect().height();
            let scrolled = ScrollArea::vertical()
                .max_height((height - 260.0).clamp(size::ROW_TWO_LINE, 300.0))
                .show(ui, |ui| {
                    for c in pinned {
                        let id = egui::Id::unique(("zalor-pin-limit", c.id.as_str()));
                        let avatar = |ui: &egui::Ui, center| {
                            special_chat::avatar(ui, state, c, center, size::AVATAR);
                        };
                        ListRow::new(id, &c.name)
                            .avatar(&avatar)
                            .show_with(ui, |ui| {
                                if Button::secondary(t("list.unpin")).show(ui).clicked() {
                                    intent = Some(ListIntent::Pin(c.id.clone(), false));
                                }
                            });
                    }
                });
            crate::components::scroll::finger_scroll(ui, &scrolled);
            ui.add_space(space::M);
            match Footer::new(t("list.pin"))
                .enabled(blocked.is_none())
                .show(ui)
            {
                Some(Choice::Confirm) => intent = Some(ListIntent::Pin(want.clone(), true)),
                Some(Choice::Cancel) => cancelled = true,
                None => {}
            }
            ui.add_space(space::L);
        });
        if cancelled || closed || intent == Some(ListIntent::Pin(want.clone(), true)) {
            self.want = None;
        }
        intent
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_pin_limit_fits() {
        let (model, _commands) = crate::test_support::chats();
        let core = model.lock();
        let mut dialog = PinLimitDialog::default();
        dialog.open(zalor_model::ConvId::new("u:2"));
        fits_a_finger("chat-pin-limit", |ui| {
            dialog.show(ui.ctx(), core.state());
        });
    }
}
