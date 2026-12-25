//! Where to forward a selection, the questions before anything is deleted, and the choices of
//! "On this day".

use egui::{Context, Id, RichText, Ui};
use zalor_model::{ConvId, MsgId, State};

use super::{Action, Gallery, GalleryPrefs, chat_name, sender_name};
use crate::components::button::Button;
use crate::components::dialog::{Choice, ConfirmDialog, Footer};
use crate::components::dropdown::Dropdown;
use crate::components::switch::Switch;
use crate::components::text_field::TextField;
use crate::i18n::{t, tf};
use crate::messages::picker;
use crate::tokens::{space, text};
use crate::{modal, theme};

pub(super) enum Dialog {
    Forward {
        picks: Vec<(ConvId, MsgId)>,
        search: String,
        targets: Vec<String>,
        note: String,
    },
    Delete(Vec<(ConvId, MsgId)>),
    RemoveCopies(Vec<String>),
    Memories,
}

impl Dialog {
    pub fn forward(picks: Vec<(ConvId, MsgId)>) -> Self {
        Self::Forward {
            picks,
            search: String::new(),
            targets: Vec::new(),
            note: String::new(),
        }
    }
}

/// The forward dialog's search, chosen chats and note.
type Form<'a> = (&'a mut String, &'a mut Vec<String>, &'a mut String);

impl Gallery {
    /// The chats to forward to and a note; true while it stays open.
    fn forward(
        &mut self,
        ctx: &Context,
        state: &State,
        picks: &[(ConvId, MsgId)],
        mut form: Form<'_>,
        out: &mut Vec<Action>,
    ) -> bool {
        let (send, closed) = modal::show_form(
            ctx,
            "zalor-gallery-forward",
            t("chat.forward_title"),
            420.0,
            true,
            &mut form,
            |ui, (search, targets, note)| {
                ui.add_space(space::L);
                picker::search_field(ui, search, t("chat.forward_search"));
                ui.add_space(space::S);
                let rows = crate::forward_dialog::candidates(state, search);
                picker::list(ui, state, &rows, targets, "zalor-gallery-forward", 300.0);
                ui.separator();
                crate::components::dialog::body(ui, |ui| {
                    TextField::new("zalor-gallery-note", note)
                        .hint(t("chat.forward_note"))
                        .show(ui);
                });
            },
            |ui, (_, targets, note)| {
                let n = tf("newgroup.selected", &[("n", &targets.len().to_string())]);
                let sent = Footer::new(t("chat.forward"))
                    .without_cancel()
                    .note(&n)
                    .enabled(!targets.is_empty())
                    .show(ui)
                    == Some(Choice::Confirm);
                sent.then(|| (targets.clone(), note.clone()))
            },
        );
        if let Some((targets, note)) = send {
            out.push(Action::Forward {
                picks: picks.to_vec(),
                targets: targets.iter().map(ConvId::new).collect(),
                note,
            });
            self.stop_selecting();
            false
        } else {
            !closed
        }
    }

    pub(super) fn dialogs(
        &mut self,
        ctx: &Context,
        state: &State,
        prefs: &mut GalleryPrefs,
        out: &mut Vec<Action>,
    ) {
        let notifications = self.notifications;
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let open = match &mut dialog {
            Dialog::Forward {
                picks,
                search,
                targets,
                note,
            } => self.forward(ctx, state, picks, (search, targets, note), out),
            Dialog::Delete(picks) => {
                let words = tf("gal.delete_ask", &[("n", &picks.len().to_string())]);
                let (choice, ()) = ConfirmDialog::new(
                    "zalor-gallery-delete",
                    t("recall.delete_me_only"),
                    t("common.delete"),
                )
                .danger()
                .show(ctx, |ui| {
                    ui.add(egui::Label::new(words).wrap());
                });
                if choice == Some(Choice::Confirm) {
                    let hidden = self.parts_of(picks);
                    let what = Action::DeleteForMe(picks.clone());
                    self.stop_selecting();
                    self.hold(ctx, state, what, hidden, out);
                }
                choice.is_none()
            }
            Dialog::RemoveCopies(urls) => {
                let (choice, ()) = ConfirmDialog::new(
                    "zalor-gallery-copies",
                    t("gal.remove_copies"),
                    t("gal.remove"),
                )
                .danger()
                .show(ctx, |ui| {
                    ui.add(egui::Label::new(t("gal.remove_copies_ask")).wrap());
                });
                if choice == Some(Choice::Confirm) {
                    let what = Action::RemoveCopies(urls.clone());
                    self.stop_selecting();
                    self.similar.removed(urls);
                    self.hold(ctx, state, what, std::collections::BTreeSet::new(), out);
                }
                choice.is_none()
            }
            Dialog::Memories => {
                let (done, closed) = modal::show_form(
                    ctx,
                    "zalor-gallery-memories",
                    t("gal.memories"),
                    420.0,
                    true,
                    prefs,
                    |ui, prefs| {
                        crate::components::dialog::body(ui, |ui| {
                            memories_body(ui, state, &self.view, prefs, notifications);
                        });
                    },
                    |ui, _| {
                        Footer::new(t("gal.done")).without_cancel().show(ui)
                            == Some(Choice::Confirm)
                    },
                );
                !done && !closed
            }
        };
        if open && self.dialog.is_none() {
            self.dialog = Some(dialog);
        }
    }
}

fn memories_body(
    ui: &mut Ui,
    state: &State,
    view: &super::view::View,
    prefs: &mut GalleryPrefs,
    notifications: bool,
) {
    let p = theme::palette(ui);
    if Switch::new(Id::unique("gal-on-this-day"), prefs.on_this_day)
        .show_row(ui, t("gal.memories_on"), Some(t("gal.memories_hint")))
        .clicked()
    {
        prefs.on_this_day = !prefs.on_this_day;
    }
    if notifications
        && Switch::new(Id::unique("gal-notify"), prefs.notify)
            .enabled(prefs.on_this_day)
            .show_row(ui, t("gal.notify"), Some(t("gal.notify_hint")))
            .clicked()
    {
        prefs.notify = !prefs.notify;
    }
    ui.add_space(space::L);
    ui.label(RichText::new(t("gal.left_out")).font(theme::semibold(text::BODY)));
    let mut chat: Option<ConvId> = None;
    let mut chats = vec![(None, t("gal.leave_chat").to_owned())];
    chats.extend(
        super::view::by_name(&view.chats, |c| chat_name(state, c))
            .into_iter()
            .filter(|(c, _)| !prefs.left_out_chats.contains(c))
            .map(|(c, n)| (Some(c), n)),
    );
    if Dropdown::new("gal-leave-chat", t("gal.leave_chat"))
        .full_width()
        .show(ui, &chats, &mut chat)
        && let Some(chat) = chat
    {
        prefs.left_out_chats.insert(chat);
    }
    let mut person = None;
    let mut people = vec![(None, t("gal.leave_person").to_owned())];
    people.extend(
        super::view::by_name(&view.senders, |u| sender_name(state, u))
            .into_iter()
            .filter(|(u, _)| !prefs.left_out_people.contains(u))
            .map(|(u, n)| (Some(u), n)),
    );
    if Dropdown::new("gal-leave-person", t("gal.leave_person"))
        .full_width()
        .show(ui, &people, &mut person)
        && let Some(person) = person
    {
        prefs.left_out_people.insert(person);
    }
    let mut back_chat = None;
    // A hidden chat keeps its place in the choice, but is not named.
    for c in prefs
        .left_out_chats
        .iter()
        .filter(|c| state.gallery_chat_shown(c))
    {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(chat_name(state, c)).color(p.text));
            if Button::text(t("gal.include")).show(ui).clicked() {
                back_chat = Some(c.clone());
            }
        });
    }
    let mut back_person = None;
    for u in prefs
        .left_out_people
        .iter()
        .filter(|u| view.senders.contains(*u))
    {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(sender_name(state, u)).color(p.text));
            if Button::text(t("gal.include")).show(ui).clicked() {
                back_person = Some(u.clone());
            }
        });
    }
    if let Some(c) = back_chat {
        prefs.left_out_chats.remove(&c);
    }
    if let Some(u) = back_person {
        prefs.left_out_people.remove(&u);
    }
}
