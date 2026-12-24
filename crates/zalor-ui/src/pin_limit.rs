//! The "Pin conversation" dialog shown instead of a pin past the account's limit (the original's
//! `POP_PINNED_CONVERSATION`): the tab's pinned conversations, each with Unpin, and "Pin" once
//! there is room.

use egui::{Context, ScrollArea, Sense, vec2};
use zalor_model::{ConvId, State};

use crate::chat_list_menu::ListIntent;
use crate::i18n::{t, tf};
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
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.add_space(16.0);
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
            ui.add_space(8.0);
            let mut pinned: Vec<_> = state
                .conversations()
                .filter(|c| c.tab == conv.tab && c.is_pinned())
                .collect();
            pinned.sort_by_key(|c| std::cmp::Reverse(c.pin_ts));
            ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for c in pinned {
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        let (rect, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
                        special_chat::avatar(ui, state, c, rect.center(), 32.0);
                        ui.label(&c.name);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(16.0);
                            if ui.button(t("list.unpin")).clicked() {
                                intent = Some(ListIntent::Pin(c.id.clone(), false));
                            }
                        });
                    });
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                cancelled = ui.button(t("common.cancel")).clicked();
                let pin = egui::Button::new(t("list.pin"));
                if ui.add_enabled(blocked.is_none(), pin).clicked() {
                    intent = Some(ListIntent::Pin(want.clone(), true));
                }
            });
            ui.add_space(12.0);
        });
        if cancelled || closed || intent == Some(ListIntent::Pin(want.clone(), true)) {
            self.want = None;
        }
        intent
    }
}
