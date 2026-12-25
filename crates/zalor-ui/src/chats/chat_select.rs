//! Selecting several conversations in the chat list to mark them read, move them between the
//! tabs, label them, delete them or leave the groups among them, as the Android client's
//! long-press selection does. Every action reuses the single-chat command of the row menu.

use crate::tokens::pad;
use egui::{Align2, Context, Pos2, RichText, Ui, vec2};
use zalor_model::group_admin::{AdminWhat, Role};
use zalor_model::{AdminCommand, ChatTab, ConvId, State};

use crate::chat_list_menu::{Bulk, ListIntent};
use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::dialog::{self, Choice, ConfirmDialog};
use crate::components::{menu_body, touch_rows};
use crate::i18n::{t, tf};
use crate::tokens::{space, text};
use crate::{icons, modal, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Confirm {
    Delete,
    Leave,
}

#[derive(Default)]
pub struct Selection {
    /// Selection mode is on while this is `Some`.
    picked: Option<Vec<ConvId>>,
    confirm: Option<Confirm>,
    silent: bool,
    /// The picks came from [`Selection::ask_delete`]: refusing drops them.
    asked: bool,
    /// Groups a bulk leave was sent for, to report the ones the server refused.
    leaving: Vec<ConvId>,
    /// The refusal to show: the group's name and the server's reason.
    failed: Option<(String, String)>,
}

/// What an answered dialog asks for.
#[derive(Default)]
pub struct Outcome {
    pub intents: Vec<ListIntent>,
    pub admin: Vec<AdminCommand>,
}

impl Selection {
    pub fn active(&self) -> bool {
        self.picked.is_some()
    }

    pub fn contains(&self, conv: &ConvId) -> bool {
        self.picked.as_ref().is_some_and(|p| p.contains(conv))
    }

    pub fn start(&mut self, conv: ConvId) {
        self.picked = Some(vec![conv]);
    }

    pub fn toggle(&mut self, conv: &ConvId) {
        let Some(picked) = &mut self.picked else {
            return;
        };
        if let Some(at) = picked.iter().position(|c| c == conv) {
            picked.remove(at);
        } else {
            picked.push(conv.clone());
        }
    }

    /// Picks `convs` and asks to delete them (the Strangers folder's "Delete all").
    pub fn ask_delete(&mut self, convs: Vec<ConvId>) {
        if !convs.is_empty() {
            self.picked = Some(convs);
            self.confirm = Some(Confirm::Delete);
            self.asked = true;
        }
    }

    pub fn cancel(&mut self) {
        self.asked = false;
        self.picked = None;
        self.confirm = None;
    }

    /// The picked conversations that are still in the list.
    fn chosen(&self, state: &State) -> Vec<ConvId> {
        self.picked
            .iter()
            .flatten()
            .filter(|c| state.conversation(c).is_some())
            .cloned()
            .collect()
    }

    /// The groups a bulk leave would leave: not those the account is known to own, which have
    /// to be handed over first.
    fn leavable(&self, state: &State) -> Vec<ConvId> {
        let mut chosen = self.chosen(state);
        chosen.retain(|c| {
            state
                .conversation(c)
                .is_some_and(zalor_model::Conversation::is_group)
                && state.my_role(c) != Role::Owner
        });
        chosen
    }

    /// The bar above the rows: how many are picked and what can be done with them.
    pub fn bar(&mut self, ui: &mut Ui, state: &State, tab: ChatTab, out: &mut Vec<ListIntent>) {
        if !self.active() {
            return;
        }
        let chosen = self.chosen(state);
        let any = !chosen.is_empty();
        let mut done = false;
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(pad::L, 0))
            .show(ui, |ui| {
                touch_rows(ui);
                ui.spacing_mut().item_spacing.y = space::XS;
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(tf("select.count", &[("n", &chosen.len().to_string())]))
                            .font(theme::semibold(text::BODY)),
                    );
                    if Button::text(t("common.cancel")).show(ui).clicked() {
                        done = true;
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    if Button::secondary(t("list.mark_read"))
                        .enabled(any)
                        .show(ui)
                        .clicked()
                    {
                        out.push(ListIntent::Bulk(Bulk::Read, chosen.clone()));
                        done = true;
                    }
                    if state.privacy().separate_tabs() {
                        let (label, archive) = match tab {
                            ChatTab::Focused => ("list.move_other", true),
                            ChatTab::Other => ("list.move_focused", false),
                        };
                        if Button::secondary(t(label)).enabled(any).show(ui).clicked() {
                            out.push(ListIntent::Bulk(Bulk::MoveTab(archive), chosen.clone()));
                            done = true;
                        }
                    }
                    bar_menu(ui, "list.label", any, |ui| {
                        let labels = state
                            .labels()
                            .iter()
                            .map(|l| (Some(l.id), l.text.as_str()))
                            .chain([(None, t("select.no_label"))]);
                        for (id, text) in labels {
                            if crate::components::menu::entry(ui, crate::icons::TAG_SIMPLE, text)
                                .clicked()
                            {
                                out.push(ListIntent::Bulk(Bulk::Label(id), chosen.clone()));
                                done = true;
                                ui.close();
                            }
                        }
                    });
                    let archived = chosen.iter().all(|c| state.is_archived(c)) && any;
                    let label = if archived {
                        "list.unarchive"
                    } else {
                        "list.archive"
                    };
                    if Button::secondary(t(label)).enabled(any).show(ui).clicked() {
                        out.push(ListIntent::Bulk(Bulk::Archive(!archived), chosen.clone()));
                        done = true;
                    }
                    done |= mute_and_folder_menus(ui, state, &chosen, out);
                    if Button::danger(t("list.delete"))
                        .enabled(any)
                        .show(ui)
                        .clicked()
                    {
                        self.confirm = Some(Confirm::Delete);
                    }
                    if !self.leavable(state).is_empty()
                        && Button::danger(t("select.leave")).show(ui).clicked()
                    {
                        self.confirm = Some(Confirm::Leave);
                        self.silent = false;
                    }
                });
            });
        ui.add_space(space::XS);
        if done {
            self.cancel();
        }
    }

    /// The checkbox drawn on a row's avatar while selecting.
    pub fn mark(&self, ui: &Ui, conv: &ConvId, avatar_center: Pos2) {
        if !self.active() {
            return;
        }
        let p = theme::palette(ui);
        let at = avatar_center + vec2(15.0, 15.0);
        let (fill, glyph) = if self.contains(conv) {
            (p.primary_fill, Some(icons::CHECK))
        } else {
            (p.divider, None)
        };
        ui.painter().circle_filled(at, 9.0, fill);
        if let Some(glyph) = glyph {
            ui.painter().text(
                at,
                Align2::CENTER_CENTER,
                glyph,
                theme::regular(text::CAPTION),
                p.on_primary,
            );
        }
    }

    /// The confirmations and the report of a refused leave.
    pub fn dialogs(&mut self, ctx: &Context, state: &State) -> Outcome {
        let mut out = Outcome::default();
        self.report(ctx, state);
        let Some(confirm) = self.confirm else {
            return out;
        };
        let targets = match confirm {
            Confirm::Delete => self.chosen(state),
            Confirm::Leave => self.leavable(state),
        };
        let n = targets.len().to_string();
        let (title, message, ok) = match confirm {
            Confirm::Delete => (
                "list.delete",
                tf("select.delete_confirm", &[("n", &n)]),
                "common.delete",
            ),
            Confirm::Leave => (
                "select.leave",
                tf("select.leave_confirm", &[("n", &n)]),
                "select.leave",
            ),
        };
        let silent = &mut self.silent;
        let (answer, ()) = ConfirmDialog::new("zalor-select-confirm", t(title), t(ok))
            .danger()
            .width(380.0)
            .show(ctx, |ui| {
                ui.add(egui::Label::new(message).wrap());
                if confirm == Confirm::Leave {
                    let id = egui::Id::unique("zalor-select-silent");
                    if Checkbox::new(id, *silent, t("select.leave_silent"))
                        .show_row(ui, None)
                        .clicked()
                    {
                        *silent = !*silent;
                    }
                }
            });
        match answer {
            Some(Choice::Confirm) => {
                match confirm {
                    Confirm::Delete => {
                        out.intents
                            .extend(targets.into_iter().map(ListIntent::Delete));
                    }
                    Confirm::Leave => {
                        let silent = self.silent;
                        self.leaving.clone_from(&targets);
                        out.admin.extend(
                            targets
                                .into_iter()
                                .map(|conv| AdminCommand::Leave { conv, silent }),
                        );
                    }
                }
                self.cancel();
            }
            Some(Choice::Cancel) => self.refuse(),
            None => {}
        }
        out
    }

    fn refuse(&mut self) {
        if self.asked {
            self.cancel();
        } else {
            self.confirm = None;
        }
    }

    fn report(&mut self, ctx: &Context, state: &State) {
        if let Some(failure) = state.group_admin().failure()
            && failure.what == AdminWhat::Leave
            && let Some(conv) = &failure.conv
            && let Some(at) = self.leaving.iter().position(|c| c == conv)
        {
            self.leaving.remove(at);
            let name = state
                .conversation(conv)
                .map_or_else(|| conv.to_string(), |c| c.name.clone());
            self.failed = Some((name, failure.reason.clone()));
        }
        let Some((name, reason)) = &self.failed else {
            return;
        };
        let text = tf("select.leave_failed", &[("name", name), ("reason", reason)]);
        let ((), closed) = modal::show(
            ctx,
            "zalor-select-failed",
            t("select.leave"),
            380.0,
            true,
            |ui| {
                dialog::body(ui, |ui| {
                    ui.add(egui::Label::new(text).wrap());
                });
            },
        );
        if closed {
            self.failed = None;
        }
    }
}

/// A button of the selection bar that opens a menu. Not in a `Ui` of its own: in a wrapped row
/// that takes what is left of the line and squeezes the button into a column of letters.
fn bar_menu(ui: &mut Ui, key: &'static str, enabled: bool, body: impl FnOnce(&mut Ui)) {
    let response = Button::secondary(t(key)).enabled(enabled).show(ui);
    egui::Popup::menu(&response).show(|ui| {
        ui.set_min_width(170.0);
        menu_body(ui, body);
    });
}

/// The mute and "add to folder" menus of the selection bar; whether one was used.
fn mute_and_folder_menus(
    ui: &mut Ui,
    state: &State,
    chosen: &[ConvId],
    out: &mut Vec<ListIntent>,
) -> bool {
    let mut done = false;
    let any = !chosen.is_empty();
    bar_menu(ui, "mute.mute", any, |ui| {
        if let Some(choice) = crate::chat_list_menu::mute_choices(ui) {
            out.push(ListIntent::Bulk(Bulk::Mute(choice), chosen.to_vec()));
            done = true;
            ui.close();
        }
    });
    if !state.arrangement().folders.is_empty() {
        bar_menu(ui, "folders.add_to", any, |ui| {
            for f in &state.arrangement().folders {
                if crate::components::menu::entry(ui, crate::icons::FOLDER, &f.name).clicked() {
                    let bulk = Bulk::Folder(f.id, true);
                    out.push(ListIntent::Bulk(bulk, chosen.to_vec()));
                    done = true;
                    ui.close();
                }
            }
        });
    }
    done
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_selection_question_fits() {
        let (model, _commands) = crate::test_support::chats();
        let core = model.lock();
        let mut selection = Selection {
            picked: Some(vec![zalor_model::ConvId::new("g:1")]),
            confirm: Some(Confirm::Leave),
            ..Selection::default()
        };
        fits_a_finger("zalor-select-confirm", |ui| {
            selection.dialogs(ui.ctx(), core.state());
        });
    }

    #[test]
    fn a_refused_leave_fits() {
        let (model, _commands) = crate::test_support::chats();
        let core = model.lock();
        let mut selection = Selection {
            failed: Some((crate::test_support::LONG.into(), "not allowed".into())),
            ..Selection::default()
        };
        fits_a_finger("zalor-select-failed", |ui| {
            selection.dialogs(ui.ctx(), core.state());
        });
    }
}
