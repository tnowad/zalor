//! The "Clean up" page of Contacts: friends who share a phone number, friends without a chat for
//! a long time, and vCard export and import. Everything here is worked out on this device; Zalo
//! cannot merge accounts, so nothing is merged or removed without the user doing it.

use std::sync::mpsc::{Receiver, TryRecvError};

use egui::{RichText, ScrollArea, Ui};
use zalor_model::contacts::{Imported, QUIET_AFTER_DAYS, parse_vcards, write_vcards};
use zalor_model::{Profile, State, UserId};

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
    saving: Option<Receiver<bool>>,
    imported: Option<Imported>,
    message: Option<&'static str>,
}

/// The cards of the file at `path`; `None` when it cannot be read or is too large.
fn read_cards(path: &std::path::Path) -> Option<Vec<zalor_model::contacts::Card>> {
    use std::io::Read;
    // Read with a bound: a device or a pipe has no length to check beforehand.
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_FILE {
        return None;
    }
    Some(parse_vcards(&String::from_utf8_lossy(&bytes)))
}

/// Asks where to save and writes `text` there, off the UI thread.
#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
fn save(text: String) -> Receiver<bool> {
    let (done, written) = std::sync::mpsc::channel();
    let asked = crate::leaving::mark();
    let spawned = std::thread::Builder::new()
        .name("zalor-vcard-save".into())
        .spawn(move || {
            let dialog = rfd::FileDialog::new().set_file_name("zalor-contacts.vcf");
            let Some(path) = dialog.save_file() else {
                return;
            };
            // Nothing of an account that signed out while the dialog was open.
            if !crate::leaving::stands(asked) {
                return;
            }
            let result = std::fs::write(path, text);
            if let Err(e) = &result {
                log::warn!("cannot write the vCard file: {e}");
            }
            // The page may be gone by now.
            let _ = done.send(result.is_ok());
        });
    if let Err(e) = spawned {
        log::warn!("cannot open the save dialog: {e}");
    }
    written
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
        if let Some(rx) = &self.saving {
            match rx.try_recv() {
                Ok(written) => {
                    self.saving = None;
                    self.message = Some(t(if written {
                        "contacts.tidy.saved"
                    } else {
                        "contacts.tidy.save_failed"
                    }));
                }
                Err(TryRecvError::Empty) => ui
                    .ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100)),
                Err(TryRecvError::Disconnected) => self.saving = None,
            }
        }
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
        if state.contacts().friends().is_none() {
            note(ui, t("contacts.tidy.loading"));
            return;
        }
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
            let date = time_fmt::local_naive(last)
                .map_or_else(String::new, |d| d.format("%d/%m/%Y").to_string());
            let line = tf("contacts.tidy.last_message", &[("date", &date)]);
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
                self.message = None;
                self.saving = Some(save(write_vcards(&state.export_cards())));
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

#[cfg(test)]
mod tests {
    use zalor_model::{
        ClientEvent, ContactsEvent, Conversation, ConversationKind, Preview, Timestamp,
    };

    use super::*;

    /// Two friends on one number, one of them quiet, and an import that found a stranger.
    fn state() -> State {
        let mut s = crate::responsive_tests::signed_in_state();
        let friend = |id: &str, name: &str| Profile {
            user_id: UserId::new(id),
            display_name: name.into(),
            avatar_url: None,
        };
        s.apply(ClientEvent::ProfilesLoaded(vec![
            friend("1", "Trần Thị Bích Ngọc với một cái tên rất là dài"),
            friend("2", "Bình"),
        ]));
        s.apply(ClientEvent::Contacts(ContactsEvent::FriendsLoaded(vec![
            (UserId::new("1"), "84912345678".into()),
            (UserId::new("2"), "0912345678".into()),
        ])));
        let user = UserId::new("2");
        let mut chat = Conversation::new(
            zalor_model::direct_conv_id(&user),
            ConversationKind::Direct { peer: user.clone() },
            "Bình",
        );
        chat.last_activity = Timestamp(1_000);
        chat.last_message = Some(Preview {
            sender: user,
            text: "x".into(),
            ts: Timestamp(1_000),
        });
        s.apply(ClientEvent::ConversationsLoaded(vec![chat]));
        s
    }

    fn page_with_import() -> Tidy {
        let mut page = Tidy::default();
        page.imported(Imported {
            friends: 1,
            notes: 1,
            others: vec![(
                "Một người có tên dài ơi là dài trong tệp danh bạ".into(),
                "+84 900 000 000".into(),
            )],
        });
        page
    }

    #[test]
    fn the_clean_up_page_fits_a_finger() {
        let state = state();
        let mut page = page_with_import();
        crate::responsive_tests::fits_a_finger("clean up", |ui| {
            page.show(ui, &state, &mut Vec::new());
        });
    }

    #[test]
    fn nothing_is_picked_or_done_by_drawing_the_page() {
        let state = state();
        let mut page = Tidy::default();
        let mut actions = Vec::new();
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        for _ in 0..3 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                page.show(ui, &state, &mut actions);
            });
            out.textures_delta.clear();
        }
        assert!(actions.is_empty());
        assert_eq!(state.duplicate_phones().len(), 1);
        assert_eq!(state.quiet_friends(time_fmt::now()).len(), 1);
    }

    #[test]
    fn an_oversized_file_is_not_read() {
        let dir = std::env::temp_dir().join(format!("zalor-vcard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("big.vcf");
        std::fs::write(&path, "BEGIN:VCARD\r\nFN:A\r\nEND:VCARD\r\n").unwrap();
        assert_eq!(read_cards(&path).map(|c| c.len()), Some(1));
        std::fs::write(&path, vec![b'a'; usize::try_from(MAX_FILE).unwrap() + 1]).unwrap();
        assert!(read_cards(&path).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
