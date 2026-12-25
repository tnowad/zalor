use std::cell::RefCell;
use std::sync::Arc;

use super::page::{Run, show};
use super::report::{self, Results};
use super::*;
use crate::ui_tests::responsive_tests::fits_a_finger;
use crate::ui_tests::snapshot_tests::look_at;

thread_local! {
    pub(super) static PROBE: RefCell<Option<Arc<dyn DeviceProbe>>> = const { RefCell::new(None) };
}

/// A phone without a camera, whose other things have all answered.
struct Phone;

impl DeviceProbe for Phone {
    fn system(&self) -> String {
        "Pixel 7, Android 14 (API 34)".into()
    }
    fn has(&self, part: Part) -> bool {
        part != Part::Camera
    }
    fn post_notification(&self, _: &str, _: &str, _: &str, _: &str) -> bool {
        false
    }
    fn set_alarm(&self, _: &str, _: &str) -> bool {
        true
    }
    fn answers(&self) -> Answers {
        Answers::default()
    }
    fn ask_finger(&self, _: &str, _: &str) {}
    fn check_keys(&self) -> Option<bool> {
        Some(true)
    }
    fn start_camera(&self) {}
    fn camera_pictures(&self) -> u32 {
        0
    }
    fn stop_camera(&self) {}
    fn share_text(&self, _: &str) {}
    fn reset(&self) {}
}

fn on_a_phone() {
    PROBE.set(Some(Arc::new(Phone)));
}

/// Every step's page, and the results.
fn each_page(mut check: impl FnMut(usize, &mut Run)) {
    for at in 0..=Run::steps().len() {
        let mut run = Run::default();
        run.open_at(at);
        check(at, &mut run);
    }
}

#[test]
fn a_computer_gets_the_steps_it_can_do_and_a_phone_all_of_them() {
    PROBE.set(None);
    assert_eq!(
        Run::steps(),
        [Step::Frames, Step::Sound, Step::Picker, Step::Drag]
    );
    on_a_phone();
    assert_eq!(Run::steps(), Step::ALL);
}

#[test]
fn every_step_fits_a_finger() {
    on_a_phone();
    each_page(|_, run| {
        fits_a_finger("device check", |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                let _ = show(ui, run);
            });
        });
    });
}

#[test]
fn a_look_at_the_steps() {
    on_a_phone();
    each_page(|at, run| {
        look_at(
            &format!("devcheck-{at}"),
            &|_, _| Vec::new(),
            &mut |ui: &mut egui::Ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let _ = show(ui, run);
                });
            },
        );
    });
}

#[test]
fn results_are_kept_and_reported_without_anything_else() {
    let mut results = Results::default();
    results.set(Step::Sound, Outcome::Failed, "microphone level 0%".into());
    results.set(Step::Camera, Outcome::Absent, String::new());
    results.set(Step::Drag, Outcome::Worked, String::new());
    let read = Results::read(&results.write());
    assert_eq!(read, results);
    assert_eq!(Results::read("rubbish\nsound\tmaybe\n"), Results::default());

    let report = report::build("Pixel 7, Android 14 (API 34)", &Step::ALL, &read);
    for want in [
        "Pixel 7, Android 14 (API 34)",
        "Sound and microphone: failed (microphone level 0%)",
        "Camera: not on this device",
        "Start time: not tried",
        "- Sound and microphone\n",
    ] {
        assert!(report.contains(want), "{want:?} in {report}");
    }
}

/// Every failed step the report points to has its entry.
#[test]
fn each_step_has_its_entry_in_the_live_checks() {
    // A Windows checkout has "\r\n" endings.
    let doc = include_str!("../../../../../docs/live-checks.md").replace("\r\n", "\n");
    for step in Step::ALL {
        assert!(
            doc.contains(&format!("### {}\n", step.heading())),
            "{}",
            step.heading()
        );
    }
}

#[test]
fn the_checks_own_share_and_back_gesture_stay_with_it() {
    assert!(take_shared(&[], Some("zalor device check")));
    assert!(!take_shared(&[], Some("zalor device check!")));
    assert!(!take_shared(&["a.txt".into()], Some("zalor device check")));

    let ctx = egui::Context::default();
    assert!(!take_back(&ctx), "nothing waits");
    wait_for_back(&ctx);
    assert!(take_back(&ctx));
    assert!(!take_back(&ctx), "one gesture");
}
