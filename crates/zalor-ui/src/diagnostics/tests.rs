//! No test here installs the diagnostics folder: it is the process's, and would show the
//! welcome and the crash offer in other tests.

use egui::Context;
use zalor_model::State;

use super::checks::{Check, CheckId, Status};
use super::live::{Outcome, Results, STEPS, StepResult};
use super::{crash, report, ring, welcome};

/// One of every kind of thing that must not reach the disk or the report.
const SECRETS: &[&str] = &[
    "Xin chào bạn, hẹn gặp ở quán cũ",
    "Nguyễn Thị Lan",
    "0901234567",
    "090 123 4567",
    "1234567890123456789",
    "eyJhbGciOiJIUzI1NiJ9.c2VjcmV0.c2ln",
    "zpw_sek=AbC123dEf456",
    "3f9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c",
    "bao-cao-luong.xlsx",
    "/home/lan/Downloads/anh.jpg",
    "https://chat.zalo.me/?token=abc",
    "192.168.1.23",
    "lan@example.com",
];

fn assert_clean(text: &str) {
    for secret in SECRETS {
        assert!(!text.contains(secret), "{secret:?} in {text}");
        for part in ["Lan", "0901234567", "eyJ", "AbC123", "xlsx", "anh.jpg"] {
            let whole = text
                .split(|c: char| !c.is_alphanumeric() && c != '.')
                .any(|w| w == part);
            assert!(!whole, "{part} in {text}");
        }
    }
}

fn logged(secret: &str) -> String {
    ring::line(
        &log::Record::builder()
            .args(format_args!("cannot open {secret}: permission denied"))
            .level(log::Level::Warn)
            .target("zalor_ui::test")
            .file(Some("/home/lan/zalor/crates/zalor-ui/src/x.rs"))
            .line(Some(7))
            .build(),
    )
}

#[test]
fn a_stored_line_holds_no_secret() {
    for secret in SECRETS {
        let line = logged(secret);
        assert_clean(&line);
        assert!(
            line.contains("crates/zalor-ui/src/x.rs:7: [withheld] denied, permission"),
            "{line}"
        );
    }
}

#[test]
fn a_crash_record_has_the_place_and_stack_but_no_message() {
    let trace = "   0: zalor_ui::app::draw\n             at /home/lan/.cargo/registry/src/i-1/egui-0.3/src/a.rs:1:2\n";
    for secret in SECRETS {
        let message = format!("byte index 3 is not a char boundary of `{secret}`");
        let text = crash::describe(
            "worker-0901234567",
            Some(("/home/lan/zalor/apps/zalor/src/main.rs", 9)),
            &message,
            trace,
        );
        assert_clean(&text);
        assert!(text.contains("place: apps/zalor/src/main.rs:9"), "{text}");
        assert!(text.contains("zalor_ui::app::draw"), "{text}");
        assert!(text.contains("at egui-0.3/src/a.rs:1:2"), "{text}");
        assert!(text.contains("thread: worker-\n"), "{text}");
    }
}

#[test]
fn the_report_holds_no_secret() {
    let mut results = Results::default();
    for (step, secret) in STEPS.iter().zip(SECRETS.iter().skip(2)) {
        results.set(
            step.0,
            StepResult {
                outcome: Some(Outcome::Fail),
                note: format!("stopped at {secret} here"),
            },
        );
    }
    let crash = crash::describe("main", None, SECRETS[0], "");
    let lines: Vec<String> = SECRETS.iter().map(|s| logged(s)).collect();
    let text = report::compose(
        &report::facts(&State::new()),
        &[Check::new(CheckId::Camera, Status::Limited)],
        Some(5 << 20),
        Some(&crash),
        &results,
        &lines,
    );
    assert_clean(&text);
    for part in [
        "session: signed out",
        "camera: limited",
        "storage used: 5 MiB",
        "sign-in: fail (stopped at [..] here)",
        "crash at ",
        "[withheld] denied, permission",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
}

#[test]
fn every_step_has_its_words() {
    for (_, todo, expect) in STEPS {
        for key in [*todo, *expect] {
            assert_ne!(crate::i18n::t(key), key);
        }
    }
}

#[test]
fn the_newest_changes_are_picked() {
    let log = "# Changelog\n\n## Unreleased\n\n## 0.2\n\n### Fixed\n- One `thing`\n  and more.\n- Two\n\n## 0.1\n- Old\n";
    assert_eq!(
        welcome::section(log),
        ["### Fixed", "- One thing and more.", "- Two"]
    );
    assert!(!welcome::latest_changes().is_empty());
}

#[test]
fn the_pages_work_under_a_finger() {
    use crate::ui_tests::responsive_tests::fits_a_finger;
    let state = State::new();
    for view in [
        super::page::View::Home,
        super::page::View::Diagnostics,
        super::page::View::LiveChecks,
        super::page::View::WhatsNew,
    ] {
        let mut page = super::page::HelpState::default();
        let mut opened: Option<Context> = None;
        fits_a_finger("help", |ui| {
            if opened.as_ref() != Some(ui.ctx()) {
                super::page::open(ui.ctx(), view);
                opened = Some(ui.ctx().clone());
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                super::page::show(ui, &state, &mut page);
            });
        });
    }
}
