//! The app lock never goes into a backup, only the fact that there was one: a restore of such a
//! backup asks for a new lock before the chats are shown.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use egui::Ui;
use zalor_model::app_lock::LockStore;

use crate::components::button::Button;
use crate::i18n::t;
use crate::theme;
use crate::tokens::{space, text};

/// The accounts that have a lock on this device, for who writes and restores backups.
static SET: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
/// The accounts that are to be asked, also noted on disk until they have answered.
static ASK: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
/// Where they are noted, in the data directory.
static KEPT: Mutex<Option<PathBuf>> = Mutex::new(None);
const DIR: &str = "ask-lock";

fn marker(uid: &str) -> Option<PathBuf> {
    let plain = !uid.is_empty() && uid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    kept.as_ref().filter(|_| plain).map(|dir| dir.join(uid))
}

/// Keeps the open questions in `data` and takes up those an earlier run left.
pub fn keep_in(data: &Path) {
    let dir = data.join(DIR);
    let left = fs::read_dir(&dir).into_iter().flatten().flatten();
    ASK.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(left.filter_map(|e| e.file_name().into_string().ok()));
    *KEPT.lock().unwrap_or_else(PoisonError::into_inner) = Some(dir);
}

pub fn note(uid: &str, set: bool) {
    let mut all = SET.lock().unwrap_or_else(PoisonError::into_inner);
    if set {
        all.insert(uid.to_owned());
    } else {
        all.remove(uid);
    }
}

pub(crate) fn note_all(store: &LockStore) {
    for uid in store.0.keys() {
        note(uid, true);
    }
}

pub fn has(uid: &str) -> bool {
    SET.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(uid)
}

/// A backup of `uid` that was made with a lock is being restored: asks, unless there is a lock
/// here. Called before what it holds reaches the screen.
pub fn ask(uid: &str) {
    if has(uid) {
        return;
    }
    ASK.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(uid.to_owned());
    if let Some(file) = marker(uid) {
        let written = file
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(&file, b""));
        if let Err(e) = written {
            log::warn!("cannot keep the app lock question: {e}");
        }
    }
}

pub fn pending(uid: &str) -> bool {
    ASK.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(uid)
}

pub(crate) fn answered(uid: &str) {
    ASK.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(uid);
    if let Some(file) = marker(uid) {
        let _ = fs::remove_file(file);
    }
}

/// What the user chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Set,
    NotNow,
}

/// The question, in place of the window.
pub(crate) fn screen(ui: &mut Ui) -> Option<Answer> {
    let mut answer = None;
    egui::CentralPanel::default().show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.set_max_width(ui.available_width().min(360.0));
                ui.add_space(space::XL);
                ui.label(
                    egui::RichText::new(t("restorelock.question"))
                        .font(theme::semibold(text::HEADLINE)),
                );
                ui.add_space(space::L);
                if Button::primary(t("restorelock.set")).show(ui).clicked() {
                    answer = Some(Answer::Set);
                }
                if Button::secondary(t("restorelock.not_now"))
                    .show(ui)
                    .clicked()
                {
                    answer = Some(Answer::NotNow);
                }
            });
        });
    });
    answer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::responsive_tests::fits_a_finger;
    use crate::snapshot_tests::look_at;

    #[test]
    fn the_question_fits_a_finger_and_is_asked_only_without_a_lock() {
        fits_a_finger("restored lock", |ui| {
            screen(ui);
        });
        note("restored-lock-has", true);
        ask("restored-lock-has");
        assert!(!pending("restored-lock-has"));
    }

    #[test]
    fn an_unanswered_question_is_asked_again_after_a_restart() {
        let data = std::env::temp_dir().join(format!("zalor-ask-lock-{}", std::process::id()));
        keep_in(&data);
        ask("restart-7");
        // What a new run starts with: nothing in memory.
        ASK.lock().unwrap().remove("restart-7");
        assert!(!pending("restart-7"));
        keep_in(&data);
        assert!(pending("restart-7"));
        answered("restart-7");
        keep_in(&data);
        assert!(!pending("restart-7"));
        let _ = fs::remove_dir_all(data);
    }

    #[test]
    fn look() {
        look_at("restored-lock", &|_, _| Vec::new(), &mut |ui| {
            screen(ui);
        });
    }
}
