//! The folders dialog: the user's folders and their order, and one folder's name, icon and
//! rules.

use egui::{Context, Id, RichText, ScrollArea, Ui};
use zalor_model::organizer::arrange::{ChatKind, Folder, MAX_FOLDER_NAME, MAX_FOLDERS, Slot};
use zalor_model::{ConvId, State};

use crate::chat_list::{FOLDER_ICONS, slot_name};
use crate::components::button::Button;
use crate::components::checkbox::Checkbox;
use crate::components::dialog::{self, Choice, ConfirmDialog, Footer};
use crate::components::icon_button::IconButton;
use crate::components::scroll::finger_scroll;
use crate::components::switch::Switch;
use crate::components::text_field::TextField;
use crate::components::{radio, section};
use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::tokens::{size, space, text};
use crate::{icons, input_mode, modal, theme};

/// The height of the list of chats to choose from.
const CHATS_HEIGHT: f32 = 240.0;

/// The folder being edited; an id of 0 is a new one.
#[derive(Default)]
struct Draft {
    folder: Folder,
    search: String,
}

#[derive(Default)]
pub(crate) struct FolderDialog {
    open: bool,
    editing: Option<Draft>,
    deleting: Option<u32>,
}

impl FolderDialog {
    pub fn open(&mut self) {
        self.open = true;
    }

    pub fn show(&mut self, ctx: &Context, core: &mut ModelCore) {
        if core.state().account().is_none() {
            *self = Self::default();
        }
        if !self.open {
            return;
        }
        if self.editing.is_some() {
            self.editor(ctx, core);
        } else if self.deleting.is_some() {
            self.confirm_delete(ctx, core);
        } else {
            self.manager(ctx, core);
        }
    }

    fn manager(&mut self, ctx: &Context, core: &mut ModelCore) {
        let mut act = None;
        let state = core.state();
        let ((), closed) = modal::show(
            ctx,
            "zalor-folders",
            t("folders.title"),
            440.0,
            true,
            |ui| {
                dialog::body(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = space::S;
                    manager_body(ui, state, &mut act);
                });
            },
        );
        match act {
            Some(Act::Move(slot, down)) => {
                core.state_mut().arrange(|a| a.move_slot(slot, down));
            }
            Some(Act::Edit(id)) => {
                let folder = core.state().arrangement().folder(id).cloned();
                self.editing = Some(Draft {
                    folder: folder.unwrap_or_default(),
                    search: String::new(),
                });
            }
            Some(Act::Delete(id)) => self.deleting = Some(id),
            Some(Act::MediaBoxTab(on)) => {
                core.state_mut().arrange(|a| a.media_box_tab = on);
            }
            Some(Act::Returns(on)) => core.state_mut().set_archive_stays(!on),
            None => {}
        }
        if closed {
            self.open = false;
        }
    }

    fn editor(&mut self, ctx: &Context, core: &mut ModelCore) {
        let Some(mut draft) = self.editing.take() else {
            return;
        };
        let state = core.state();
        let title = if draft.folder.id == 0 {
            t("folders.new")
        } else {
            t("folders.edit")
        };
        // Enter in the name saves, as the button does.
        let (choice, closed) = modal::show_form(
            ctx,
            "zalor-folder-edit",
            title,
            440.0,
            true,
            &mut draft,
            |ui, draft| {
                dialog::body(ui, |ui| editor_body(ui, state, draft));
            },
            |ui, draft| {
                Footer::new(t("folders.save"))
                    .enabled(!draft.folder.name.trim().is_empty())
                    .show(ui)
            },
        );
        match choice {
            Some(Choice::Confirm) => {
                core.state_mut()
                    .arrange(|a| a.put_folder(draft.folder.clone()));
            }
            Some(Choice::Cancel) => {}
            None if closed => {}
            None => self.editing = Some(draft),
        }
    }

    fn confirm_delete(&mut self, ctx: &Context, core: &mut ModelCore) {
        let Some(id) = self.deleting else { return };
        let Some(name) = core
            .state()
            .arrangement()
            .folder(id)
            .map(|f| f.name.clone())
        else {
            self.deleting = None;
            return;
        };
        let (choice, ()) = ConfirmDialog::new(
            "zalor-folder-delete",
            t("folders.delete"),
            t("common.delete"),
        )
        .danger()
        .width(380.0)
        .show(ctx, |ui| {
            ui.add(egui::Label::new(tf("folders.delete_body", &[("name", &name)])).wrap());
        });
        match choice {
            Some(Choice::Confirm) => {
                core.state_mut().arrange(|a| a.delete_folder(id));
                self.deleting = None;
            }
            Some(Choice::Cancel) => self.deleting = None,
            None => {}
        }
    }
}

enum Act {
    Move(Slot, bool),
    Edit(u32),
    Delete(u32),
    MediaBoxTab(bool),
    Returns(bool),
}

fn manager_body(ui: &mut Ui, state: &State, act: &mut Option<Act>) {
    let arrangement = state.arrangement();
    let slots: Vec<Slot> = arrangement
        .slots()
        .into_iter()
        .filter(|s| match s {
            Slot::Focused | Slot::Folder(_) => true,
            Slot::Other => state.privacy().separate_tabs(),
            Slot::MediaBox => arrangement.media_box_tab && !state.organizer().media_box_off,
        })
        .collect();
    let p = theme::palette(ui);
    for (at, slot) in slots.iter().enumerate() {
        let (name, icon) = slot_name(state, *slot);
        let side = input_mode::target(ui.ctx(), size::CONTROL);
        ui.horizontal(|ui| {
            let wide = ui.available_width() > ICON_FROM;
            grip(ui, *slot, &name, side, act);
            if wide {
                ui.label(RichText::new(icon).size(size::ICON).color(p.text_secondary));
            }
            let buttons = if matches!(slot, Slot::Folder(_)) {
                4.0
            } else {
                2.0
            };
            let room = ui.available_width() - buttons * (side + ui.spacing().item_spacing.x);
            ui.allocate_ui_with_layout(
                egui::vec2(room.max(40.0), side),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(room.max(40.0));
                    ui.add(egui::Label::new(name.as_ref()).truncate());
                },
            );
            let mut button = |ui: &mut Ui, glyph, hint: &str, on: bool, chosen: Act| {
                if IconButton::new(glyph, hint).enabled(on).show(ui).clicked() {
                    *act = Some(chosen);
                }
            };
            let up = tf("folders.move_up", &[("name", &name)]);
            button(ui, icons::CARET_UP, &up, at > 0, Act::Move(*slot, false));
            let down = tf("folders.move_down", &[("name", &name)]);
            let last = at + 1 == slots.len();
            button(ui, icons::CARET_DOWN, &down, !last, Act::Move(*slot, true));
            if let Slot::Folder(id) = *slot {
                let edit = tf("folders.edit_name", &[("name", &name)]);
                button(ui, icons::PENCIL_SIMPLE, &edit, true, Act::Edit(id));
                let delete = tf("folders.delete_name", &[("name", &name)]);
                button(ui, icons::X, &delete, true, Act::Delete(id));
            }
        });
    }
    if Button::primary(t("folders.new"))
        .enabled(arrangement.folders.len() < MAX_FOLDERS)
        .full_width()
        .show(ui)
        .clicked()
    {
        *act = Some(Act::Edit(0));
    }
    ui.separator();
    if !state.organizer().media_box_off {
        let on = arrangement.media_box_tab;
        let id = Id::unique("zalor-folders-mediabox");
        if Switch::new(id, on)
            .show_row(ui, t("folders.media_box_tab"), None)
            .clicked()
        {
            *act = Some(Act::MediaBoxTab(!on));
        }
    }
    let returns = !arrangement.archive_stays;
    let id = Id::unique("zalor-folders-returns");
    if Switch::new(id, returns)
        .show_row(
            ui,
            t("folders.archive_returns"),
            Some(t("folders.archive_returns_hint")),
        )
        .clicked()
    {
        *act = Some(Act::Returns(!returns));
    }
    ui.label(
        RichText::new(t("folders.local_note"))
            .size(crate::theme::scaled(text::CAPTION))
            .color(p.text_secondary),
    );
}

/// The row width from which its icon is shown beside the grip.
const ICON_FROM: f32 = 340.0;

/// What a finger or the mouse drags to move `slot`, one place for each row's height it goes.
/// Only the grip takes the drag, so the list still scrolls from anywhere else.
fn grip(ui: &mut Ui, slot: Slot, name: &str, side: f32, act: &mut Option<Act>) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(side * 0.6, side), egui::Sense::hover());
    // The id is the slot's, so the drag goes on after the row has moved.
    let id = Id::unique(("zalor-folder-grip", slot_key(slot)));
    let response = ui.interact(
        rect.expand2(egui::vec2(side * 0.2, 0.0)),
        id,
        egui::Sense::drag(),
    );
    let hint = tf("folders.drag", &[("name", name)]);
    crate::components::named(&response, || hint.clone());
    let pulled = id.with("pulled");
    if response.dragged() {
        let step = side + ui.spacing().item_spacing.y;
        let mut y = ui.data(|d| d.get_temp::<f32>(pulled)).unwrap_or(0.0);
        y += response.drag_delta().y;
        if y.abs() > step / 2.0 {
            *act = Some(Act::Move(slot, y > 0.0));
            y -= step.copysign(y);
        }
        ui.data_mut(|d| d.insert_temp(pulled, y));
    } else {
        ui.data_mut(|d| d.remove::<f32>(pulled));
    }
    let p = theme::palette(ui);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        icons::DOTS_SIX_VERTICAL,
        egui::FontId::proportional(size::ICON),
        p.text_secondary,
    );
    response.on_hover_cursor(egui::CursorIcon::Grab);
}

fn slot_key(slot: Slot) -> (u8, u32) {
    match slot {
        Slot::Focused => (0, 0),
        Slot::Other => (1, 0),
        Slot::MediaBox => (2, 0),
        Slot::Folder(id) => (3, id),
    }
}

/// Draws the editor.
fn editor_body(ui: &mut Ui, state: &State, draft: &mut Draft) {
    ui.spacing_mut().item_spacing.y = space::S;
    section::title(ui, t("folders.name"));
    let unnamed = draft.folder.name.is_empty();
    let mut field = TextField::new("zalor-folder-name", &mut draft.folder.name)
        .submits()
        .char_limit(MAX_FOLDER_NAME);
    // A new folder is opened to be named; an old one mostly to change its chats, which a
    // phone's keyboard would cover.
    if unnamed {
        field = field.autofocus();
    }
    field.show(ui);
    section::title(ui, t("folders.icon"));
    ui.horizontal_wrapped(|ui| {
        for (at, glyph) in (0_u8..).zip(FOLDER_ICONS) {
            let hint = tf("folders.icon_n", &[("n", &(at + 1).to_string())]);
            if IconButton::new(glyph, &hint)
                .active(draft.folder.icon == at)
                .show(ui)
                .clicked()
            {
                draft.folder.icon = at;
            }
        }
    });
    section::title(ui, t("folders.rules"));
    ui.add(egui::Label::new(t("folders.rules_hint")).wrap());
    let kinds = [
        (ChatKind::Any, t("folders.kind_any")),
        (ChatKind::People, t("list.filter_people")),
        (ChatKind::Groups, t("list.filter_groups")),
    ];
    let rules = &mut draft.folder.rules;
    radio::show(ui, "zalor-folder-kind", &kinds, &mut rules.kind);
    for label in state.labels() {
        let on = rules.labels.contains(&label.id);
        let name = label.display_name();
        let id = Id::unique(("zalor-folder-label", label.id));
        if Checkbox::new(id, on, &name).show_row(ui, None).clicked() {
            if on {
                rules.labels.remove(&label.id);
            } else {
                rules.labels.insert(label.id);
            }
        }
    }
    // Hidden ones are kept, and never counted.
    let chosen = rules.chats.iter().filter(|c| !state.is_hidden(c)).count();
    let chosen = chosen.to_string();
    section::title(ui, &tf("folders.chats", &[("n", &chosen)]));
    TextField::search("zalor-folder-search", &mut draft.search)
        .hint(t("chats.search"))
        .show(ui);
    chat_choices(ui, state, draft);
}

/// The chats that can be put in by hand, the hidden ones never among them.
fn chat_choices(ui: &mut Ui, state: &State, draft: &mut Draft) {
    let query = draft.search.trim();
    let chats: Vec<(&ConvId, &str)> = state
        .conversations()
        .filter(|c| !state.is_hidden(&c.id))
        .filter(|c| query.is_empty() || zalor_model::text::matches_search(&c.name, query))
        .map(|c| (&c.id, c.name.as_str()))
        .collect();
    let height = input_mode::target(ui.ctx(), size::CONTROL);
    let scrolled = ScrollArea::vertical()
        .id_salt("zalor-folder-chats")
        .max_height(CHATS_HEIGHT)
        .show_rows(ui, height, chats.len(), |ui, range| {
            for (conv, name) in &chats[range] {
                let rules = &mut draft.folder.rules;
                let on = rules.chats.contains(*conv);
                let id = Id::unique(("zalor-folder-chat", conv.as_str()));
                ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
                    ui.set_min_height(height);
                    ui.set_max_height(height);
                    // One line: the rows of this list are all as tall.
                    let mut cut: String = name.replace('\n', " ").chars().take(40).collect();
                    let room = ui.available_width() - 2.0 * size::ICON_LARGE;
                    let font = theme::regular(text::BODY);
                    let wide = |words: &str| {
                        ui.painter()
                            .layout_no_wrap(
                                words.to_owned(),
                                font.clone(),
                                egui::Color32::PLACEHOLDER,
                            )
                            .size()
                            .x
                    };
                    if wide(&cut) > room {
                        while !cut.is_empty() && wide(&format!("{cut}\u{2026}")) > room {
                            cut.pop();
                        }
                        cut.push('\u{2026}');
                    }
                    if Checkbox::new(id, on, &cut).show_row(ui, None).clicked() {
                        if on {
                            rules.chats.remove(*conv);
                        } else {
                            rules.chats.insert((*conv).clone());
                        }
                    }
                });
            }
        });
    finger_scroll(ui, &scrolled);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chats::snooze::tests::{enter_after_tabbing, signed_in};

    #[test]
    fn enter_in_the_name_saves_the_folder() {
        let model = signed_in();
        let mut dialog = FolderDialog {
            open: true,
            editing: Some(Draft::default()),
            deleting: None,
        };
        enter_after_tabbing("Gia đình", |ctx| dialog.show(ctx, &mut model.lock()));
        let core = model.lock();
        let folders = &core.state().arrangement().folders;
        assert_eq!(
            folders.iter().map(|f| &f.name).collect::<Vec<_>>(),
            ["Gia đình"]
        );
    }
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;

    #[test]
    fn the_folders_fit() {
        let (model, _commands) = crate::test_support::chats();
        let mut core = model.lock();
        let mut dialog = FolderDialog::default();
        dialog.open();
        fits_a_finger("zalor-folders", |ui| {
            dialog.manager(ui.ctx(), &mut core);
        });
    }

    #[test]
    fn the_folder_editor_fits() {
        let (model, _commands) = crate::test_support::chats();
        let mut core = model.lock();
        let mut dialog = FolderDialog {
            open: true,
            editing: Some(Draft::default()),
            ..FolderDialog::default()
        };
        fits_a_finger("zalor-folder-edit", |ui| {
            dialog.editor(ui.ctx(), &mut core);
        });
    }

    #[test]
    fn deleting_a_folder_fits() {
        let (model, _commands) = crate::test_support::chats();
        let mut core = model.lock();
        let mut id = None;
        core.state_mut().arrange(|a| {
            id = a.put_folder(Folder {
                name: "Công việc".into(),
                ..Default::default()
            });
        });
        let mut dialog = FolderDialog {
            open: true,
            deleting: id,
            ..FolderDialog::default()
        };
        fits_a_finger("zalor-folder-delete", |ui| {
            dialog.confirm_delete(ui.ctx(), &mut core);
        });
    }
}
