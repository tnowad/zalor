//! "Add members to the call" (Zalo PC's `GROUP_CALL` picker with `isAddUser`): the group's
//! members who are not in the running group call, to tick and ring.

use crate::components::checkbox::Checkbox;
use crate::components::dialog::Footer;
use crate::components::text_field::TextField;
use crate::tokens::space;
use egui::{Context, ScrollArea};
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
        let (confirmed, closed) = modal::show_form(
            ctx,
            "zalor-call-add",
            t("group_call.add_title"),
            360.0,
            true,
            self,
            |ui, this| {
                let p = theme::palette(ui);
                ui.add_space(space::M);
                TextField::search("call-add-search", &mut this.search)
                    .hint(t("group_call.add_search"))
                    .show(ui);
                ui.add_space(space::M);
                if candidates.is_empty() {
                    ui.label(t("group_call.add_nobody"));
                }
                let scrolled = ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                    for user in &candidates {
                        let name = state.display_name(user);
                        if !this.search.trim().is_empty() && !matches_search(name, &this.search) {
                            continue;
                        }
                        let on = this.picked.contains(user);
                        let room = on || this.picked.len() < free;
                        let id = egui::Id::unique(("call-add", user));
                        let row = Checkbox::new(id, on, name).enabled(room);
                        if row.show_row(ui, None).clicked() {
                            if on {
                                this.picked.retain(|u| u != user);
                            } else {
                                this.picked.push(user.clone());
                            }
                        }
                    }
                });
                finger_scroll(ui, &scrolled);
                if this.picked.len() >= free {
                    ui.colored_label(
                        p.text_secondary,
                        tf(
                            "group_call.add_full",
                            &[("n", &MAX_GROUP_CALL_USERS.to_string())],
                        ),
                    );
                }
            },
            |ui, this| {
                Footer::new(t("group_call.add_confirm"))
                    .without_cancel()
                    .enabled(!this.picked.is_empty())
                    .show(ui)
                    .is_some()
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
