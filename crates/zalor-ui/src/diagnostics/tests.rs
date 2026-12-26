//! No test here installs the diagnostics folder: it is the process's, and would show the
//! welcome and the crash offer in other tests.

use egui::Context;
use zalor_model::State;

use super::checks::{Check, CheckId, Status};
use super::live::{Outcome, Results, STEPS, StepResult};
use super::{crash, report, ring, welcome};
use crate::i18n::{Lang, with_lang};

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
    "Thảo",
    "g7654321098765432",
    "+84 901 234 567",
    "C:\\Users\\Thảo\\Luong.docx",
    "tt-group-wpa.chat.zalo.me",
];

/// Names and words: no mask can tell them apart from the rest of a note, so what the user
/// types there goes into the report as typed (the page says so under the field).
const WORDS_ONLY: &[&str] = &["Xin chào bạn, hẹn gặp ở quán cũ", "Nguyễn Thị Lan", "Thảo"];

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

/// The formatted log lines of calls, chat looks, contact tools, catalogs and the realtime
/// events, and of the chat export: whatever their value holds, the stored line has none of it.
#[test]
fn the_newer_log_lines_store_nothing_of_their_values() {
    let line = |args: std::fmt::Arguments<'_>| {
        let record = log::Record::builder()
            .args(args)
            .level(log::Level::Warn)
            .target("zalor_ui::test")
            .file(Some("crates/zalor-ui/src/x.rs"))
            .line(Some(7))
            .build();
        ring::line(&record)
    };
    for secret in SECRETS {
        for stored in [
            line(format_args!("a catalog change failed: {secret}")),
            line(format_args!("a product photo upload failed: {secret}")),
            line(format_args!(
                "a realtime event could not be handled: {secret}"
            )),
            line(format_args!("call: cannot open a UDP socket: {secret}")),
            line(format_args!("call check: microphone: {secret}")),
            line(format_args!("cannot write the vCard file: {secret}")),
            line(format_args!("cannot open the save dialog: {secret}")),
            line(format_args!("a thumbnail was not uploaded: {secret}")),
            line(format_args!(
                "cannot read the synced history of a conversation: {secret}"
            )),
            line(format_args!("a download for keeping failed: {secret}")),
            line(format_args!(
                "cannot take a message out of the synced history: {secret}"
            )),
        ] {
            assert_clean(&stored);
            assert!(stored.contains("x.rs:7: [withheld]"), "{stored}");
        }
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
    for (step, secret) in STEPS
        .iter()
        .zip(SECRETS.iter().filter(|s| !WORDS_ONLY.contains(s)))
    {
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

/// Java takes the permission reasons from the end of the labels Rust hands over: a label added
/// after them would be shown as a reason.
#[test]
fn the_permission_reasons_are_the_last_labels() {
    let rust = include_str!("../../../../apps/zalor-android/src/notify/mod.rs");
    let list = rust.split("fn publish_labels()").nth(1).expect("the list");
    let list = list.split("];").next().unwrap_or_default();
    let keys: Vec<&str> = list
        .split("t(\"")
        .skip(1)
        .filter_map(|p| p.split('"').next())
        .collect();
    assert_eq!(
        keys[keys.len() - 4..],
        [
            "permission.continue",
            "permission.notifications",
            "permission.microphone",
            "permission.camera",
        ]
    );
    let java = include_str!(
        "../../../../apps/zalor-android/android/app/src/main/java/io/github/tnowad/zalor/Notify.java"
    );
    assert!(
        java.contains("setReasons(labels[n - 4], labels[n - 3], labels[n - 2], labels[n - 1])")
    );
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
fn whats_new_is_said_only_when_written_in_the_language_shown() {
    let release = welcome::release();
    assert!(!release.contains('-'), "{release}");
    for lang in Lang::ALL {
        with_lang(lang, || {
            let written = crate::i18n::t("whatsnew.version");
            let notes = welcome::notes_for(written);
            assert!(!notes.is_empty());
            assert!(notes.iter().all(|n| !n.starts_with("whatsnew.")));
            assert!(welcome::notes_for("0.0.0").is_empty());
        });
    }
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
        super::page::View::DeviceCheck,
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

/// The published nightly logged the whole settings, with the account id, chosen folders and
/// device names. Such a line, in the terminal's or the journal's form, is not passed on.
#[test]
fn the_settings_line_of_an_old_log_does_not_reach_the_report() {
    let dump = "settings saved: Settings { sync_handled: {\"123456789012345\"}, \
                download_dir: Some(\"/home/lan/Zalo\"), microphone: \"Lan's headset\" }";
    let lines = [
        format!("[2026-12-25T01:02:03Z INFO  zalor::settings::store] {dump}"),
        format!("<6>zalor::settings::store: {dump}"),
        format!("2026-12-25 01:02:03 I zalor::settings::store: {dump}"),
    ];
    let text = report::compose(
        &report::facts(&State::new()),
        &[],
        None,
        None,
        &Results::default(),
        &lines,
    );
    for private in ["123456789012345", "/home/", "headset", "download_dir"] {
        assert!(!text.to_lowercase().contains(private), "{private}: {text}");
    }
}
