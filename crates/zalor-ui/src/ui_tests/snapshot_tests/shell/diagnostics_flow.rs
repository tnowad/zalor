//! The welcome, the crash offer and "What's new", each from one start of zalor to the next,
//! through the real window. Every test has its own diagnostics folder.

use std::path::PathBuf;

use zalor_model::{Account, ClientEvent, UserId};

use super::{Shell, scenes};
use crate::diagnostics::{crash, read_in, save_in, welcome};
use crate::dialogs::{Dialog, Page};
use crate::i18n::t;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("zalor-flow-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder");
        Self(dir)
    }

    /// What a start does before the window: the last run's panics become the last crash.
    fn start(&self, mut shell: Shell) -> Shell {
        crash::keep_previous(&self.0);
        shell.app.keep_marks_in(self.0.clone());
        shell.frames(8);
        shell
    }

    fn panic(&self) {
        let text = crash::describe("main", Some(("crates/x/src/a.rs", 1)), "boom", "");
        crash::record(&self.0, true, &text);
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn signed_in() -> Shell {
    Shell::new(|core| {
        core.apply(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("me"),
            display_name: "Me".into(),
            phone: None,
            avatar_url: None,
        }));
    })
}

#[test]
fn the_welcome_is_shown_before_the_first_sign_in_only() {
    let folder = Folder::new("welcome");
    let mut shell = folder.start(scenes::login());
    assert!(shell.text_at(t("welcome_start.title")).is_some());
    shell.click_text(t("welcome_start.continue"));
    assert!(shell.text_at(t("welcome_start.title")).is_none());
    // Neither the next start, signed out or in, nor "What's new" about the first version.
    let shell = folder.start(scenes::login());
    assert!(shell.text_at(t("welcome_start.title")).is_none());
    let shell = folder.start(signed_in());
    assert!(shell.text_at(t("whatsnew.text")).is_none());
}

#[test]
fn whats_new_is_said_once_after_an_update() {
    let folder = Folder::new("whats-new");
    save_in(&folder.0, welcome::WELCOMED, "1");
    save_in(&folder.0, welcome::SEEN_VERSION, "0.0.1");
    let mut shell = folder.start(signed_in());
    shell.click_text(t("help.whats_new"));
    assert_eq!(shell.dialog(), Some(Dialog::Settings(Page::Help)));
    assert!(shell.text_at(t("whatsnew.text")).is_none());
    assert_eq!(
        read_in(&folder.0, welcome::SEEN_VERSION).as_deref(),
        Some(welcome::mark().as_str())
    );
    let shell = folder.start(signed_in());
    assert!(shell.text_at(t("whatsnew.text")).is_none());
}

#[test]
fn whats_new_is_said_again_when_the_notes_changed_within_a_release() {
    let folder = Folder::new("whats-new-nightly");
    save_in(&folder.0, welcome::WELCOMED, "1");
    // What an earlier build of the same release noted: the release alone.
    save_in(&folder.0, welcome::SEEN_VERSION, welcome::release());
    let shell = folder.start(signed_in());
    assert!(shell.text_at(t("whatsnew.text")).is_some());
}

#[test]
fn someone_signed_in_already_is_not_welcomed_later() {
    let folder = Folder::new("upgrade");
    let mut shell = folder.start(signed_in());
    assert!(shell.text_at(t("welcome_start.title")).is_none());
    shell.click_text(t("common.dismiss"));
    assert!(shell.text_at(t("whatsnew.text")).is_none());
    // After a sign-out.
    let shell = folder.start(scenes::login());
    assert!(shell.text_at(t("welcome_start.title")).is_none());
}

#[test]
fn a_crash_is_offered_once_and_a_normal_end_is_not_one() {
    let folder = Folder::new("crash");
    save_in(&folder.0, welcome::WELCOMED, "1");
    save_in(&folder.0, welcome::SEEN_VERSION, &welcome::mark());
    // Killed, updated or shut down: nothing was recorded.
    let shell = folder.start(signed_in());
    assert!(shell.text_at(t("crash.title")).is_none());
    // A panic, then an end as it should be.
    folder.panic();
    crash::clean_exit_in(&folder.0);
    let shell = folder.start(signed_in());
    assert!(shell.text_at(t("crash.title")).is_none());
    // A crash.
    folder.panic();
    let mut shell = folder.start(signed_in());
    assert!(shell.text_at(t("crash.title")).is_some());
    shell.click_text(t("crash.show"));
    assert_eq!(shell.dialog(), Some(Dialog::Settings(Page::Help)));
    assert!(shell.text_at(t("diag.checks")).is_some());
    // The report is read in more than the line or two it would shrink to.
    let page = egui::pos2(1000.0, 500.0);
    for _ in 0..20 {
        match shell.text_at(t("diag.make_report")) {
            Some(at) if at.y < 700.0 => {
                shell.click_at(at);
                break;
            }
            _ => shell.scroll_at(page, -100.0),
        }
    }
    for _ in 0..10 {
        shell.scroll_at(egui::pos2(1000.0, 800.0), -200.0);
    }
    assert_eq!(shell.whole_text("== self-checks =="), Some(true));
    let shell = folder.start(signed_in());
    assert!(shell.text_at(t("crash.title")).is_none());
}

#[test]
fn whats_new_waits_while_a_chat_is_open() {
    let folder = Folder::new("busy");
    save_in(&folder.0, welcome::WELCOMED, "1");
    let shell = folder.start(scenes::group());
    assert!(shell.text_at(t("whatsnew.text")).is_none());
    // Not taken for seen.
    assert_eq!(read_in(&folder.0, welcome::SEEN_VERSION), None);
    let shell = folder.start(signed_in());
    assert!(shell.text_at(t("whatsnew.text")).is_some());
}

#[test]
fn a_crash_is_offered_on_the_sign_in_screen_too() {
    let folder = Folder::new("crash-signed-out");
    save_in(&folder.0, welcome::WELCOMED, "1");
    folder.panic();
    let mut shell = folder.start(scenes::login());
    shell.click_text(t("crash.show"));
    assert!(shell.text_at(t("diag.checks")).is_some());
    let shell = folder.start(scenes::login());
    assert!(shell.text_at(t("crash.title")).is_none());
}

#[test]
fn the_systems_reason_is_offered_once() {
    let folder = Folder::new("exit");
    let offered = || crash::take_pending(&folder.0);
    crash::system_exit_in(&folder.0, "user requested", 1000, false);
    assert!(!offered());
    crash::system_exit_in(&folder.0, "native crash", 2000, true);
    assert!(offered() && !offered());
    // The same record at the next start.
    crash::system_exit_in(&folder.0, "native crash", 2000, true);
    assert!(!offered());
    // A later one does not carry the older crash with it.
    crash::system_exit_in(&folder.0, "not responding", 3000, true);
    let text = read_in(&folder.0, "last-crash.txt").expect("a record");
    assert!(
        text.contains("not responding") && !text.contains("native"),
        "{text}"
    );
    // A panic and the system's word about the same run stay together.
    folder.panic();
    crash::keep_previous(&folder.0);
    crash::system_exit_in(&folder.0, "crash", 4000, true);
    let text = read_in(&folder.0, "last-crash.txt").expect("a record");
    assert!(
        text.contains("a.rs:1") && text.contains("system exit: crash"),
        "{text}"
    );
}

/// Writes the picture when `ZALOR_SNAPSHOT_DIR` is set.
fn save(shell: &Shell, name: &str) {
    if let Some(dir) = std::env::var_os("ZALOR_SNAPSHOT_DIR") {
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).expect("create the snapshot folder");
        shell.canvas().save(&dir.join(format!("{name}.png")));
    }
}

/// An accent saved before is on the sign-in screen from the start, not only after signing in.
#[test]
fn the_sign_in_screen_is_drawn_in_the_saved_accent() {
    use crate::look::Accent;

    let mut shell = scenes::login();
    let mut prefs = crate::app_prefs::AppPrefs::default();
    prefs.look.accent = Accent::Rose;
    let other = scenes::login().app;
    shell.app = std::mem::replace(&mut shell.app, other).with_app_prefs(prefs);
    for dark in [false, true] {
        shell.set_dark(dark);
        assert_eq!(
            shell.ctx.global_style().visuals.text_cursor.stroke.color,
            crate::theme::palette_with(dark, Accent::Rose).primary
        );
        save(
            &shell,
            if dark {
                "signin-rose-dark"
            } else {
                "signin-rose"
            },
        );
    }
}

#[test]
fn a_call_without_the_microphone_says_so() {
    use zalor_model::{CallProblem, CallUpdate, ConvId, ListEvent};

    for size in [[320, 568], [1280, 800]] {
        let conv = ConvId::new("u:1");
        let mut shell = Shell::build(
            |core| {
                core.apply(ClientEvent::LoggedIn(Account {
                    user_id: UserId::new("me"),
                    display_name: "Me".into(),
                    phone: None,
                    avatar_url: None,
                }));
                core.apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
                core.apply(ClientEvent::CallStarted {
                    call_id: 7,
                    conv: conv.clone(),
                    peer: UserId::new("1"),
                    video: false,
                });
                core.apply(ClientEvent::CallUpdate(CallUpdate::Problem {
                    problem: CallProblem::MicrophoneDenied,
                    refused: false,
                }));
                core.state_mut().dismiss_call_problem();
            },
            &[],
            size,
        );
        shell.frames(6);
        assert!(shell.text_at(t("call.open_settings")).is_some(), "{size:?}");
        save(&shell, &format!("call-mic-off-{}", size[0]));
    }
}
