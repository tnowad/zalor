//! The "Clean up" page of Contacts: friends who share a phone number, friends without a chat for
//! a long time, and vCard export and import. Everything here is worked out on this device; Zalo
//! cannot merge accounts, so nothing is merged or removed without the user doing it.

use std::sync::mpsc::{Receiver, TryRecvError};

use egui::{RichText, ScrollArea, Ui};
use zalor_model::contacts::{Imported, QUIET_AFTER_DAYS, parse_vcards, write_vcards};
use zalor_model::{Profile, State, Timestamp, UserId};

use super::{ContactsAction, page};
use crate::attach::pick::PickKind;
use crate::components::button::Button;
use crate::components::empty_state::EmptyState;
use crate::components::list_row::ListRow;
use crate::components::scroll::finger_scroll;
use crate::components::section;
use crate::i18n::{t, tf};
use crate::tokens::{size, space};
use crate::{avatar, icons, theme, time_fmt};

/// Largest vCard file read.
const MAX_FILE: u64 = 4 * 1024 * 1024;

/// The page's state: the file dialog waited for and what the last import did.
#[derive(Default)]
pub(crate) struct Tidy {
    picking: Option<Receiver<Vec<std::path::PathBuf>>>,
    imported: Option<Imported>,
    message: Option<&'static str>,
}

/// The cards of the file at `path`; `None` when it cannot be read or is too large.
fn read_cards(path: &std::path::Path) -> Option<Vec<zalor_model::contacts::Card>> {
    let size = std::fs::metadata(path).ok()?.len();
    if size > MAX_FILE {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    Some(parse_vcards(&String::from_utf8_lossy(&bytes)))
}

/// Asks where to save and writes `text` there, off the UI thread.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn save(text: String) {
    let spawned = std::thread::Builder::new()
        .name("zalor-vcard-save".into())
        .spawn(move || {
            let dialog = rfd::FileDialog::new().set_file_name("zalor-contacts.vcf");
            if let Some(path) = dialog.save_file()
                && let Err(e) = std::fs::write(path, text)
            {
                log::warn!("cannot write the vCard file: {e}");
            }
        });
    if let Err(e) = spawned {
        log::warn!("cannot open the save dialog: {e}");
    }
}

fn person_row(
    ui: &mut Ui,
    state: &State,
    list: &str,
    person: &Profile,
    line: &str,
    actions: &mut Vec<ContactsAction>,
) {
    let user: &UserId = &person.user_id;
    let paint = |ui: &Ui, center| {
        avatar::show(
            ui,
            state,
            center,
            size::AVATAR,
            (&person.display_name, user.as_str()),
            person.avatar_url.as_deref(),
        );
    };
    let mut unfriend = false;
    let response = ListRow::new(
        egui::Id::unique((list, user.as_str())),
        &person.display_name,
    )
    .subtitle(line)
    .avatar(&paint)
    .stack_trailing()
    .show_with(ui, |ui| {
        unfriend = Button::secondary(t("row.unfriend")).show(ui).clicked();
    });
    if unfriend {
        actions.push(ContactsAction::Unfriend(user.clone()));
    } else if response.clicked() {
        actions.push(ContactsAction::Profile(user.clone()));
    }
}

fn note(ui: &mut Ui, text: &str) {
    let color = theme::palette(ui).text_secondary;
    ui.add(egui::Label::new(RichText::new(text).small().color(color)).wrap());
}

impl Tidy {
    /// Takes the answer of the file dialog, if one came.
    fn poll(&mut self, ui: &Ui, actions: &mut Vec<ContactsAction>) {
        let Some(rx) = &self.picking else { return };
        match rx.try_recv() {
            Ok(paths) => {
                self.picking = None;
                if let Some(path) = paths.first() {
                    match read_cards(path) {
                        Some(cards) if !cards.is_empty() => {
                            actions.push(ContactsAction::Import(cards));
                        }
                        _ => self.message = Some(t("contacts.tidy.bad_file")),
                    }
                    crate::platform::get().inspect(|p| p.discard(&paths));
                }
            }
            Err(TryRecvError::Empty) => ui
                .ctx()
                .request_repaint_after(std::time::Duration::from_millis(100)),
            Err(TryRecvError::Disconnected) => self.picking = None,
        }
    }

    pub(super) fn imported(&mut self, done: Imported) {
        self.message = None;
        self.imported = Some(done);
    }

    pub(super) fn show(&mut self, ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
        self.poll(ui, actions);
        page(ui, icons::USERS_THREE, t("contacts.tidy"), |ui, _| {
            section::page_card(ui, |ui| {
                let scrolled = ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| self.body(ui, state, actions));
                finger_scroll(ui, &scrolled);
            });
        });
    }

    fn body(&mut self, ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
        self.cards(ui, state, actions);
        section::title(ui, t("contacts.tidy.same_phone"));
        let same = state.duplicate_phones();
        if same.is_empty() {
            note(ui, t("contacts.tidy.no_same_phone"));
        } else {
            note(ui, t("contacts.tidy.same_phone_hint"));
            for (phone, people) in same {
                for person in people {
                    person_row(
                        ui,
                        state,
                        "tidy-same",
                        person,
                        &format!("+{phone}"),
                        actions,
                    );
                }
                ui.separator();
            }
        }
        section::title(ui, t("contacts.tidy.quiet"));
        let days = QUIET_AFTER_DAYS.to_string();
        note(ui, &tf("contacts.tidy.quiet_hint", &[("n", &days)]));
        let quiet = state.quiet_friends(time_fmt::now());
        if quiet.is_empty() {
            EmptyState::new(t("contacts.tidy.no_quiet")).show(ui);
        }
        for (person, last) in quiet {
            let line = last.map_or_else(
                || t("contacts.tidy.no_message").to_owned(),
                |at: Timestamp| {
                    let date = time_fmt::local_naive(at)
                        .map_or_else(String::new, |d| d.format("%d/%m/%Y").to_string());
                    tf("contacts.tidy.last_message", &[("date", &date)])
                },
            );
            person_row(ui, state, "tidy-quiet", person, &line, actions);
        }
    }

    /// vCard export and import.
    fn cards(&mut self, ui: &mut Ui, state: &State, actions: &mut Vec<ContactsAction>) {
        section::title(ui, t("contacts.tidy.vcard"));
        note(ui, t("contacts.tidy.vcard_hint"));
        ui.horizontal_wrapped(|ui| {
            #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
            if Button::secondary(t("contacts.tidy.export"))
                .show(ui)
                .clicked()
            {
                save(write_vcards(&state.export_cards()));
            }
            if Button::secondary(t("contacts.tidy.copy"))
                .show(ui)
                .clicked()
            {
                ui.ctx().copy_text(write_vcards(&state.export_cards()));
                self.message = Some(t("contacts.tidy.copied"));
            }
            if cfg!(not(target_arch = "wasm32"))
                && Button::secondary(t("contacts.tidy.import"))
                    .show(ui)
                    .clicked()
            {
                self.imported = None;
                self.message = None;
                self.picking = Some(crate::attach::pick::spawn_dialog(PickKind::Files));
            }
        });
        if let Some(message) = self.message {
            note(ui, message);
        }
        let Some(done) = &self.imported else { return };
        note(
            ui,
            &tf(
                "contacts.tidy.imported",
                &[
                    ("friends", &done.friends.to_string()),
                    ("notes", &done.notes.to_string()),
                ],
            ),
        );
        // Numbers that are nobody's friend can be looked up one by one.
        for (name, phone) in done.others.iter().take(50) {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{name} - {phone}"));
                if Button::text(t("contacts.tidy.look_up")).show(ui).clicked() {
                    actions.push(ContactsAction::LookUp(phone.clone()));
                }
            });
        }
        ui.add_space(space::M);
    }
}
