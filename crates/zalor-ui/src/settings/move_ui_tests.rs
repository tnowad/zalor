//! Every step of the card at every size, against a made-up other side.

use std::path::PathBuf;

use crate::backup_ui::Password;
use std::sync::{Arc, Mutex};

use zalor_model::{ClientEvent, QrImage, State};

use super::*;
use crate::responsive_tests::fits_a_finger;

struct Fixed(Stage, Arc<Mutex<Vec<&'static str>>>);

impl Session for Fixed {
    fn stage(&self) -> Stage {
        self.0.clone()
    }
    fn confirm(&self, yes: bool) {
        self.1.lock().unwrap().push(if yes { "yes" } else { "no" });
    }
    fn apply(&self) {
        self.1.lock().unwrap().push("apply");
    }
}

struct Nowhere;

impl Mover for Nowhere {
    fn send(&self, _: SendOptions) -> Box<dyn Session> {
        Box::new(Fixed(Stage::Preparing, Arc::default()))
    }
    fn receive(&self, _: &str) -> Box<dyn Session> {
        Box::new(Fixed(Stage::Connecting, Arc::default()))
    }
    fn save_file(&self, _: PathBuf, _: Password, _: SendOptions) -> Box<dyn Session> {
        Box::new(Fixed(Stage::Preparing, Arc::default()))
    }
    fn open_file(&self, _: PathBuf, _: Password) -> Box<dyn Session> {
        Box::new(Fixed(Stage::Preparing, Arc::default()))
    }
    fn metered(&self) -> bool {
        true
    }
}

fn qr() -> Arc<QrImage> {
    Arc::new(QrImage::Modules {
        size: 29,
        dark: (0..29 * 29).map(|i| (i * 7 + i / 29) % 3 == 0).collect(),
    })
}

fn state() -> State {
    let mut state = State::default();
    state.apply(ClientEvent::List(zalor_model::ListEvent::HiddenPin(Some(
        zalor_model::pin_hash("1234"),
    ))));
    state
}

#[expect(clippy::field_reassign_with_default, reason = "one field of many")]
fn stages() -> Vec<(&'static str, bool, Stage)> {
    let code = "8ZQ4-7M2N-XK0P-5T9B-C3HD-V1WE".to_owned();
    let done = 1_200_000_000;
    let total = 3_400_000_000;
    let mut theirs = AppPrefs::default();
    theirs.theme = crate::app_prefs::ThemeChoice::Dark;
    let mut all = vec![
        ("preparing", true, Stage::Preparing),
        (
            "waiting",
            true,
            Stage::Waiting {
                code,
                qr: qr(),
                seconds_left: 299,
                bytes: total,
                cut: true,
            },
        ),
        (
            "confirm",
            true,
            Stage::Confirm {
                number: "482913".into(),
                bytes: 12_000,
                seconds_left: 90,
                cut: false,
            },
        ),
        ("connecting", false, Stage::Connecting),
        (
            "compare",
            false,
            Stage::Compare {
                number: "482913".into(),
            },
        ),
        (
            "running",
            false,
            Stage::Running {
                done,
                total,
                seconds_left: Some(75),
            },
        ),
        ("paused", false, Stage::Paused { done, total }),
        ("lost", true, Stage::Lost { done, total }),
        (
            "received",
            false,
            Stage::Received {
                prefs: Arc::new(Portable::of(&theirs).to_bytes()),
            },
        ),
        ("applying", false, Stage::Applying),
        ("done", false, Stage::Done { cut: true }),
    ];
    let added = crate::move_api::Parts {
        history: true,
        imported: true,
        drafts: true,
        stickers: true,
        files: 12,
    };
    for failure in [
        Failure::Unreachable,
        Failure::Damaged,
        Failure::Partly(added),
    ] {
        all.push(("failed", false, Stage::Failed(failure)));
    }
    all
}

fn pages() -> Vec<(String, Page)> {
    let mut all = vec![
        ("closed".to_owned(), Page::Closed),
        (
            "choose".to_owned(),
            Page::Choose(Box::new(Choose {
                hidden: true,
                pin: "12".into(),
                ..Choose::default()
            })),
        ),
        (
            "choose-file".to_owned(),
            Page::Choose(Box::new(Choose {
                what: What::NoFiles,
                to_file: true,
                password: "secret".into(),
                ..Choose::default()
            })),
        ),
        (
            "open".to_owned(),
            Page::Open(Box::new(Open {
                path: Some("/tmp/zalor-20261225.zalorbak".into()),
                ..Open::default()
            })),
        ),
        ("enter".to_owned(), Page::Enter(Box::default())),
    ];
    for (i, (name, sending, stage)) in stages().into_iter().enumerate() {
        let session = Box::new(Fixed(stage, Arc::default()));
        all.push((
            format!("{name}-{i}"),
            Page::Moving(Box::new(Moving::new(session, sending))),
        ));
    }
    all
}

#[test]
fn every_step_fits_a_finger() {
    let state = state();
    for (name, mut page) in pages() {
        let mut prefs = AppPrefs::default();
        // Preparing, applying and the like have their one button only.
        fits_a_finger(&format!("move {name}"), |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                draw(ui, &Nowhere, &mut page, &state, &mut prefs);
            });
        });
    }
}

#[test]
fn look() {
    let state = state();
    for (name, mut page) in pages() {
        let mut prefs = AppPrefs::default();
        crate::snapshot_tests::look_at(&format!("move-{name}"), &|_, _| Vec::new(), &mut |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                draw(ui, &Nowhere, &mut page, &state, &mut prefs);
            });
        });
    }
}
