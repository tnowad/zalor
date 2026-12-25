//! Where to forward a selection, the questions before anything is deleted, and the choices of
//! "On this day".

use egui::{Context, Id, RichText, Ui};
use zalor_model::{ConvId, MsgId, State};

use super::{Action, Gallery, GalleryPrefs, chat_name, sender_name};
use crate::CopyGroup;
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
    RemoveLookalikes(Vec<CopyGroup>),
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
        able: Option<&[(ConvId, MsgId)]>,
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
                crate::components::dialog::body(ui, |ui| {
                    limits(ui, picks.len(), able, "gal.cannot_forward");
                });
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
                    .enabled(!targets.is_empty() && able.as_ref().is_some_and(|a| !a.is_empty()))
                    .show(ui)
                    == Some(Choice::Confirm);
                sent.then(|| (targets.clone(), note.clone()))
            },
        );
        if let Some((targets, note)) = send {
            out.push(Action::Forward {
                picks: able.map(<[_]>::to_vec).unwrap_or_default(),
                targets: targets.iter().map(ConvId::new).collect(),
                note,
            });
            self.stop_selecting();
            false
        } else {
            !closed
        }
    }

    /// "Delete for me", once it is known what of it can be.
    fn delete(
        &mut self,
        ctx: &Context,
        state: &State,
        picks: &[(ConvId, MsgId)],
        out: &mut Vec<Action>,
    ) -> bool {
        let able = able(state, picks, true);
        let words = tf("gal.delete_ask", &[("n", &picks.len().to_string())]);
        let ready = able.as_ref().is_some_and(|a| !a.is_empty());
        let (choice, ()) = ConfirmDialog::new(
            "zalor-gallery-delete",
            t("recall.delete_me_only"),
            t("common.delete"),
        )
        .danger()
        .enabled(ready)
        .show(ctx, |ui| {
            ui.add(egui::Label::new(words).wrap());
            limits(ui, picks.len(), able.as_deref(), "gal.cannot_delete");
        });
        if choice == Some(Choice::Confirm)
            && let Some(able) = able
        {
            let hidden = self.parts_of(&able);
            self.stop_selecting();
            self.hold(ctx, state, Action::DeleteForMe(able), hidden, out);
        }
        choice.is_none()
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
        let asked = match &dialog {
            Dialog::Delete(picks) | Dialog::Forward { picks, .. } => Some(picks),
            _ => None,
        };
        if let Some(picks) = asked
            && self.checking.as_ref() != Some(picks)
        {
            self.checking = Some(picks.clone());
            out.push(Action::Check(picks.clone()));
        }
        let open = match &mut dialog {
            Dialog::Forward {
                picks,
                search,
                targets,
                note,
            } => {
                let able = able(state, picks, false);
                self.forward(
                    ctx,
                    state,
                    picks,
                    able.as_deref(),
                    (search, targets, note),
                    out,
                )
            }
            Dialog::Delete(picks) => self.delete(ctx, state, picks, out),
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
                    self.hold(ctx, state, what, std::collections::BTreeSet::new(), out);
                }
                choice.is_none()
            }
            Dialog::RemoveLookalikes(groups) => {
                let (choice, ()) = ConfirmDialog::new(
                    "zalor-gallery-lookalikes",
                    t("gal.remove_copies"),
                    t("gal.remove"),
                )
                .danger()
                .show(ctx, |ui| {
                    ui.add(egui::Label::new(t("gal.remove_copies_ask")).wrap());
                });
                if choice == Some(Choice::Confirm) {
                    let urls: Vec<String> = groups.iter().flat_map(|g| g.remove.clone()).collect();
                    self.similar.removed(&urls);
                    let what = Action::RemoveLookalikes(groups.clone());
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
        } else {
            self.checking = None;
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
            .filter(|(c, _)| state.gallery_chat_shown(c))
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

/// Those of `picks` the client can act on; `None` until it has answered.
fn able(state: &State, picks: &[(ConvId, MsgId)], delete: bool) -> Option<Vec<(ConvId, MsgId)>> {
    let checked = state.gallery().checked()?;
    let not = if delete {
        &checked.no_delete
    } else {
        &checked.no_forward
    };
    picks
        .iter()
        .all(|p| checked.asked.contains(p))
        .then(|| picks.iter().filter(|p| !not.contains(p)).cloned().collect())
}

/// Says before anything is pressed what will be left out, and why.
fn limits(ui: &mut Ui, asked: usize, able: Option<&[(ConvId, MsgId)]>, key: &'static str) {
    let words = match able {
        None => t("gal.checking").to_owned(),
        Some(able) if able.len() < asked => tf(key, &[("n", &(asked - able.len()).to_string())]),
        Some(_) => return,
    };
    let p = theme::palette(ui);
    ui.add(egui::Label::new(RichText::new(words).color(p.text_secondary)).wrap());
}
