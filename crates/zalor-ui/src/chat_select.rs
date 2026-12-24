//! Selecting several conversations in the chat list to mark them read, move them between the
//! tabs, label them, delete them or leave the groups among them, as the Android client's
//! long-press selection does. Every action reuses the single-chat command of the row menu.

use egui::{Align2, Context, Pos2, RichText, Ui, vec2};
use zalor_model::group_admin::{AdminWhat, Role};
use zalor_model::{AdminCommand, ChatTab, ConvId, State};

use crate::chat_list_menu::ListIntent;
use crate::i18n::{t, tf};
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
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            ui.label(
                RichText::new(tf("select.count", &[("n", &chosen.len().to_string())]))
                    .font(theme::semibold(14.0)),
            );
            if ui.button(t("common.cancel")).clicked() {
                done = true;
            }
        });
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(12, 0))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(any, egui::Button::new(t("list.mark_read")))
                        .clicked()
                    {
                        out.extend(
                            chosen
                                .iter()
                                .map(|c| ListIntent::MarkUnread(c.clone(), false)),
                        );
                        done = true;
                    }
                    if state.privacy().separate_tabs() {
                        let (label, archive) = match tab {
                            ChatTab::Focused => ("list.move_other", true),
                            ChatTab::Other => ("list.move_focused", false),
                        };
                        if ui.add_enabled(any, egui::Button::new(t(label))).clicked() {
                            out.extend(
                                chosen
                                    .iter()
                                    .map(|c| ListIntent::Archive(c.clone(), archive)),
                            );
                            done = true;
                        }
                    }
                    ui.add_enabled_ui(any, |ui| {
                        ui.menu_button(t("list.label"), |ui| {
                            let labels = state
                                .labels()
                                .iter()
                                .map(|l| (Some(l.id), l.text.as_str()))
                                .chain([(None, t("select.no_label"))]);
                            for (id, text) in labels {
                                if ui.button(text).clicked() {
                                    out.push(ListIntent::AssignMany(chosen.clone(), id));
                                    done = true;
                                    ui.close();
                                }
                            }
                        });
                    });
                    let red = theme::palette(ui).error;
                    if ui
                        .add_enabled(
                            any,
                            egui::Button::new(RichText::new(t("list.delete")).color(red)),
                        )
                        .clicked()
                    {
                        self.confirm = Some(Confirm::Delete);
                    }
                    if !self.leavable(state).is_empty()
                        && ui
                            .button(RichText::new(t("select.leave")).color(red))
                            .clicked()
                    {
                        self.confirm = Some(Confirm::Leave);
                        self.silent = false;
                    }
                });
            });
        ui.add_space(4.0);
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
            (p.primary, Some(icons::CHECK))
        } else {
            (p.divider, None)
        };
        ui.painter().circle_filled(at, 9.0, fill);
        if let Some(glyph) = glyph {
            ui.painter().text(
                at,
                Align2::CENTER_CENTER,
                glyph,
                theme::regular(12.0),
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
        let (answer, closed) =
            modal::show(ctx, "zalor-select-confirm", t(title), 380.0, true, |ui| {
                let p = theme::palette(ui);
                let mut answer = None;
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(message).wrap());
                        if confirm == Confirm::Leave {
                            ui.checkbox(silent, t("select.leave_silent"));
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            let button =
                                egui::Button::new(RichText::new(t(ok)).color(p.on_primary))
                                    .fill(p.badge);
                            if ui.add(button).clicked() {
                                answer = Some(true);
                            }
                            if ui.button(t("common.cancel")).clicked() {
                                answer = Some(false);
                            }
                        });
                    });
                answer
            });
        match answer {
            Some(true) => {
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
            Some(false) => self.refuse(),
            None if closed => self.refuse(),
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
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| ui.add(egui::Label::new(text).wrap()));
            },
        );
        if closed {
            self.failed = None;
        }
    }
}
