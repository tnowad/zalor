//! "Add members to the call" (Zalo PC's `GROUP_CALL` picker with `isAddUser`): the group's
//! members who are not in the running group call, to tick and ring.

use egui::{Button, Context, ScrollArea, TextEdit};
use zalor_model::{Call, MAX_GROUP_CALL_USERS, State, UserId, text::matches_search};

use crate::components::scroll::finger_scroll;
use crate::i18n::{t, tf};
use crate::{modal, theme};

/// The picker's state; open while `call_id` is the running call's.
#[derive(Debug, Default)]
pub(crate) struct AddPicker {
    call_id: Option<u32>,
    search: String,
    picked: Vec<UserId>,
}

impl AddPicker {
    pub(crate) fn open(&mut self, call_id: Option<u32>) {
        *self = Self {
            call_id,
            ..Self::default()
        };
    }

    /// Draws the picker while it is open. Returns the members to ring once confirmed.
    pub(crate) fn show(&mut self, ctx: &Context, state: &State) -> Option<Vec<UserId>> {
        self.call_id?;
        let call = state.call().filter(|c| c.call_id == self.call_id);
        let Some(call) = call else {
            self.call_id = None;
            return None;
        };
        let free = free_places(call);
        let candidates = state.group_call_candidates();
        self.picked.retain(|u| candidates.contains(u));
        let (confirmed, closed) = modal::show(
            ctx,
            "zalor-call-add",
            t("group_call.add_title"),
            360.0,
            true,
            |ui| {
                let p = theme::palette(ui);
                ui.add_space(8.0);
                let field = ui.add(
                    TextEdit::singleline(&mut self.search)
                        .hint_text(t("group_call.add_search"))
                        .desired_width(f32::INFINITY),
                );
                crate::keyboard::set(&field, crate::keyboard::Kind::Search);
                ui.add_space(8.0);
                if candidates.is_empty() {
                    ui.label(t("group_call.add_nobody"));
                }
                let scrolled = ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    for user in &candidates {
                        let name = state.display_name(user);
                        if !self.search.trim().is_empty() && !matches_search(name, &self.search) {
                            continue;
                        }
                        let mut on = self.picked.contains(user);
                        let room = on || self.picked.len() < free;
                        if ui
                            .add_enabled(room, egui::Checkbox::new(&mut on, name))
                            .changed()
                        {
                            if on {
                                self.picked.push(user.clone());
                            } else {
                                self.picked.retain(|u| u != user);
                            }
                        }
                    }
                });
                finger_scroll(ui, &scrolled);
                if self.picked.len() >= free {
                    ui.colored_label(
                        p.text_secondary,
                        tf(
                            "group_call.add_full",
                            &[("n", &MAX_GROUP_CALL_USERS.to_string())],
                        ),
                    );
                }
                ui.add_space(8.0);
                ui.add_enabled(
                    !self.picked.is_empty(),
                    Button::new(t("group_call.add_confirm")),
                )
                .clicked()
            },
        );
        if confirmed || closed {
            self.call_id = None;
        }
        confirmed.then(|| std::mem::take(&mut self.picked))
    }
}

/// How many more people the call takes.
fn free_places(call: &Call) -> usize {
    let there = call.group.as_ref().map_or(0, |g| g.tiles().count()) + 1;
    MAX_GROUP_CALL_USERS.saturating_sub(there)
}
