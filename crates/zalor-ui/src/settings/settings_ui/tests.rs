use egui::epaint::ClippedShape;
use egui::{Event, Pos2, Rect, vec2};

use super::*;
use crate::dialogs::{self, Dialog, DialogContext, Page};
use crate::i18n::{Lang, with_lang};
use zalor_model::storage::{HistoryAsk, HistoryKeep};

/// Runs the Settings dialog frame by frame without a window.
struct Harness {
    ctx: egui::Context,
    time: f64,
    dialog: Option<Dialog>,
    prefs: AppPrefs,
    status: BackupStatus,
    storage: crate::StorageStatus,
    page: SettingsState,
    state: State,
    actions: Vec<DialogAction>,
}

impl Harness {
    fn new(page: Page) -> Self {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        Self {
            ctx,
            time: 0.0,
            dialog: Some(Dialog::Settings(page)),
            prefs: AppPrefs::default(),
            status: BackupStatus::default(),
            storage: crate::StorageStatus::default(),
            page: SettingsState::default(),
            state: State::new(),
            actions: Vec::new(),
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> Vec<ClippedShape> {
        self.time += 0.05;
        let input = egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 900.0))),
            time: Some(self.time),
            ..Default::default()
        };
        let ctx = self.ctx.clone();
        let mut output = ctx.run_ui(input, |ui| {
            let mut extra = DialogContext {
                video: &zalor_model::VideoFeed::new(),
                desktop: &crate::desktop_prefs::DesktopInfo::default(),
                prefs: &mut self.prefs,
                backup: &self.status,
                storage: &self.storage,
                page: &mut self.page,
            };
            let actions = dialogs::show(ui.ctx(), &mut self.dialog, &self.state, &mut extra);
            self.actions.extend(actions);
        });
        output.textures_delta.clear();
        output.shapes
    }

    /// Two frames: a modal sizes itself on its first.
    fn settle(&mut self) -> Vec<ClippedShape> {
        for _ in 0..4 {
            self.frame(Vec::new());
        }
        self.frame(Vec::new())
    }

    /// Turns the wheel over the page until its end is in view.
    fn scroll_to_end(&mut self) {
        self.frame(vec![Event::PointerMoved(Pos2::new(600.0, 450.0))]);
        for _ in 0..30 {
            self.frame(vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -400.0),
                source: egui::MouseWheelSource::Unknown,
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
    }

    /// Clicks the painted text `label`. Returns the shapes of the frame after.
    fn click(&mut self, label: &str) -> Vec<ClippedShape> {
        let shapes = self.settle();
        let pos = text_center(&shapes, label)
            .unwrap_or_else(|| panic!("{label:?} is not painted: {:?}", texts(&shapes)));
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(pos)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.settle()
    }
}

fn walk<T>(
    shape: &egui::Shape,
    f: &mut impl FnMut(&egui::epaint::TextShape) -> Option<T>,
) -> Option<T> {
    match shape {
        egui::Shape::Text(t) => f(t),
        egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, f)),
        _ => None,
    }
}

fn texts(shapes: &[ClippedShape]) -> Vec<String> {
    let mut out = Vec::new();
    for s in shapes {
        let _: Option<()> = walk(&s.shape, &mut |t| {
            out.push(t.galley.text().to_owned());
            None
        });
    }
    out
}

fn text_center(shapes: &[ClippedShape], want: &str) -> Option<Pos2> {
    shapes.iter().find_map(|s| {
        walk(&s.shape, &mut |t| {
            (t.galley.text() == want).then(|| t.pos + t.galley.rect.center().to_vec2())
        })
    })
}

fn painted(shapes: &[ClippedShape], want: &str) -> bool {
    texts(shapes).iter().any(|t| t == want)
}

#[test]
fn every_page_draws_in_both_languages() {
    let pages = [
        (Page::General, "Appearance", "Giao diện"),
        (
            Page::Notifications,
            "Notify new messages",
            "Báo tin nhắn mới",
        ),
        (Page::Shortcuts, "Keyboard shortcuts", "Phím tắt"),
        (Page::Calls, "Speaker/Headphone", "Loa/Tai nghe"),
        (
            Page::Storage,
            "Save file in folder",
            "File được lưu tại thư mục",
        ),
        (
            Page::Sync,
            "Import a Zalo PC backup",
            "Nhập bản sao lưu từ Zalo PC",
        ),
        (Page::About, "About zalor", "Giới thiệu zalor"),
    ];
    for (page, en, vi) in pages {
        let mut h = Harness::new(page);
        let shapes = with_lang(Lang::En, || {
            h.frame(Vec::new());
            h.frame(Vec::new())
        });
        assert!(painted(&shapes, en), "{page:?} (en): {:?}", texts(&shapes));
        let shapes = with_lang(Lang::Vi, || {
            h.frame(Vec::new());
            h.frame(Vec::new())
        });
        assert!(painted(&shapes, vi), "{page:?} (vi): {:?}", texts(&shapes));
    }
}

fn report() -> zalor_model::storage::StorageReport {
    use zalor_model::storage::{ConvKind, ConvUsage, StorageReport};
    StorageReport {
        at_ms: 1_700_000_000_000,
        chat_data: 3 * 1024 * 1024,
        saved_files: 1024,
        cache: 2 * 1024 * 1024,
        system: 4096,
        other_accounts: 5 * 1024,
        other_account_count: 1,
        conversations: vec![ConvUsage {
            conv: zalor_model::ConvId::new("g:7"),
            kind: Some(ConvKind::Group),
            files: 3 * 1024 * 1024,
            ..ConvUsage::default()
        }],
        ..StorageReport::default()
    }
}

fn storage_jobs(h: &Harness) -> Vec<crate::StorageJob> {
    h.actions
        .iter()
        .filter_map(|a| match a {
            DialogAction::Storage(job) => Some(job.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_storage_page_asks_for_a_scan_once() {
    let mut h = Harness::new(Page::Storage);
    with_lang(Lang::En, || {
        h.settle();
        h.settle();
    });
    assert_eq!(storage_jobs(&h), [crate::StorageJob::Scan]);
}

#[test]
fn the_storage_page_shows_the_parts_and_clears_the_cache_after_asking() {
    let mut h = Harness::new(Page::Storage);
    h.storage.report = Some(report());
    with_lang(Lang::En, || {
        let shapes = h.settle();
        assert!(painted(&shapes, "Media messages"), "{:?}", texts(&shapes));
        h.scroll_to_end();
        let shapes = h.settle();
        for text in ["Cache", "System data", "Other account(s)", "5.0 KB"] {
            assert!(painted(&shapes, text), "{text}: {:?}", texts(&shapes));
        }
        assert!(storage_jobs(&h).is_empty(), "a report is there: no scan");
        // The button only asks.
        let shapes = h.click("Clear cache");
        assert!(
            painted(&shapes, "Do you want to clear cache?"),
            "{:?}",
            texts(&shapes)
        );
        assert!(storage_jobs(&h).is_empty());
        h.click("Cancel");
        assert!(storage_jobs(&h).is_empty());
        h.click("Clear cache");
        h.click("Clear");
        assert_eq!(storage_jobs(&h), [crate::StorageJob::ClearCache]);
    });
}

#[test]
fn the_storage_page_cleans_up_ticked_conversations() {
    let mut h = Harness::new(Page::Storage);
    h.storage.report = Some(report());
    with_lang(Lang::En, || {
        let shapes = h.click("Review and clean up");
        assert!(painted(&shapes, "1 conversations"), "{:?}", texts(&shapes));
        // Nothing ticked: deleting is off.
        h.click("Delete data");
        assert!(storage_jobs(&h).is_empty());
        h.click("Select all");
        let shapes = h.click("Delete data (3.0 MB)");
        assert!(
            painted(&shapes, "Note: Messages will not be deleted"),
            "{:?}",
            texts(&shapes)
        );
        h.click("Delete");
        assert_eq!(
            storage_jobs(&h),
            [crate::StorageJob::ClearConversations {
                convs: vec![zalor_model::ConvId::new("g:7")],
                types: zalor_model::storage::MediaType::ALL.to_vec(),
            }]
        );
    });
}

#[test]
fn the_auto_download_switch_and_allowed_extensions_edit_the_preferences() {
    let mut h = Harness::new(Page::Storage);
    h.storage.report = Some(report());
    h.prefs.files.trust("appimage");
    with_lang(Lang::En, || {
        assert!(h.prefs.files.auto_download);
        h.click("Download files and voice messages when they arrive");
        assert!(!h.prefs.files.auto_download);
        h.click(".appimage  ×");
        assert!(h.prefs.files.trusted_extensions.is_empty());
    });
}

#[test]
fn the_nav_lists_the_sections() {
    let mut h = Harness::new(Page::General);
    let shapes = with_lang(Lang::En, || {
        h.frame(Vec::new());
        h.frame(Vec::new())
    });
    for tab in [
        "General",
        "Notifications",
        "Shortcuts",
        "Data & storage",
        "Sync & backup",
        "About",
    ] {
        assert!(painted(&shapes, tab), "{tab}: {:?}", texts(&shapes));
    }
}

#[test]
fn the_general_switches_edit_the_preferences() {
    let mut h = Harness::new(Page::General);
    with_lang(Lang::En, || {
        assert!(!h.prefs.autostart);
        h.click("Start zalor when I log in");
        assert!(h.prefs.autostart);
        h.click("Start zalor when I log in");
        assert!(!h.prefs.autostart);

        // Start minimised needs start-at-login first.
        h.click("Start minimised to the tray");
        assert!(!h.prefs.start_minimized);
        h.click("Start zalor when I log in");
        h.click("Start minimised to the tray");
        assert!(h.prefs.autostart && h.prefs.start_minimized);

        assert_eq!(h.prefs.theme, ThemeChoice::System);
        h.click("Dark");
        assert_eq!(h.prefs.theme, ThemeChoice::Dark);
        h.click("Light");
        assert_eq!(h.prefs.theme, ThemeChoice::Light);
    });
}

#[test]
fn the_language_picker_changes_the_language_preference() {
    let mut h = Harness::new(Page::General);
    with_lang(Lang::En, || {
        assert_eq!(h.prefs.language, None);
        h.click("System default");
        h.click("Tiếng Việt");
        assert_eq!(h.prefs.language, Some(Lang::Vi));
    });
}

#[test]
fn the_notification_switches_edit_the_preferences() {
    let mut h = Harness::new(Page::Notifications);
    with_lang(Lang::En, || {
        assert!(h.prefs.notify.sound && h.prefs.notify.preview);
        h.click("Play a sound");
        assert!(!h.prefs.notify.sound);
        h.click("Show message previews");
        assert!(!h.prefs.notify.preview);
        h.click("Incoming call notifications");
        assert!(!h.prefs.notify.calls);
        h.click("Do not disturb");
        assert!(h.prefs.notify.dnd.enabled);
        // Everything below the master switch greys out with it.
        h.click("Notify new messages");
        assert!(!h.prefs.notify.enabled);
        h.click("Play a sound");
        assert!(!h.prefs.notify.sound, "a disabled switch must not toggle");
    });
}

#[test]
fn muted_conversations_are_listed_and_can_be_turned_on() {
    let mut h = Harness::new(Page::Notifications);
    let now = crate::time_fmt::now().millis();
    Arc::make_mut(&mut h.prefs.mutes).mute("someone", now + 3_600_000);
    Arc::make_mut(&mut h.prefs.mutes).mute("expired", now - 1);
    with_lang(Lang::En, || {
        h.settle();
        h.scroll_to_end();
        let shapes = h.settle();
        assert!(painted(&shapes, "someone"), "{:?}", texts(&shapes));
        assert!(!painted(&shapes, "expired"));
        h.click("Turn notifications on");
    });
    assert!(!h.prefs.mutes.is_muted("someone", now));
}

#[test]
fn the_shortcuts_page_lists_the_registry() {
    let mut h = Harness::new(Page::Shortcuts);
    // Key names differ on macOS (checked in `shortcuts`).
    h.ctx.set_os(egui::os::OperatingSystem::Nix);
    let shapes = with_lang(Lang::En, || {
        h.frame(Vec::new());
        h.frame(Vec::new())
    });
    let all = texts(&shapes);
    for want in [
        "Search conversations",
        "Create a group",
        "Ctrl+F",
        "Ctrl+Shift+B",
    ] {
        assert!(all.iter().any(|t| t == want), "{want}: {all:?}");
    }
}

/// Everything in the registry is listed, in its group, with its keys.
#[test]
fn the_shortcut_list_covers_the_registry() {
    let ctx = egui::Context::default();
    ctx.set_os(egui::os::OperatingSystem::Nix);
    crate::fonts::install(&ctx);
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 2000.0))),
            ..Default::default()
        },
        |ui| {
            with_lang(Lang::En, || shortcut_list(ui));
        },
    );
    output.textures_delta.clear();
    let all = texts(&output.shapes);
    for want in [
        "Anywhere",
        "In the message box",
        "In the picture viewer",
        "Bold",
        "Ctrl+B",
        "Italic",
        "Ctrl+Shift+B",
        "Ctrl+,",
        "Ctrl+/",
        "Go to conversation 1-9",
        "Ctrl+1 - Ctrl+9",
        "Next picture",
    ] {
        assert!(all.iter().any(|t| t == want), "{want}: {all:?}");
    }
}

#[test]
fn the_shortcut_help_dialog_draws() {
    let mut h = Harness::new(Page::General);
    h.dialog = Some(Dialog::Shortcuts);
    let shapes = with_lang(Lang::Vi, || {
        h.frame(Vec::new());
        h.frame(Vec::new())
    });
    assert!(painted(&shapes, "Phím tắt"), "{:?}", texts(&shapes));
    assert!(painted(&shapes, "Tìm kiếm trò chuyện"));
}

#[test]
fn backup_buttons_wait_for_a_file_and_a_key() {
    let mut h = Harness::new(Page::Sync);
    with_lang(Lang::En, || {
        // No file, no key: Import does nothing.
        h.click("Import messages");
        assert!(h.actions.is_empty());
        h.page.import_path = Some(PathBuf::from("/tmp/zalo.zdb"));
        h.click("Import messages");
        assert!(h.actions.is_empty(), "still no key");
        h.page.key = " secret ".into();
        h.click("Import messages");
    });
    assert_eq!(
        h.actions,
        [DialogAction::Backup(BackupRequest::ImportZalo {
            path: PathBuf::from("/tmp/zalo.zdb"),
            key: "secret".into(),
        })]
    );
    // The key is not kept after it was used.
    assert!(h.page.key.is_empty());
}

#[test]
fn restoring_asks_first() {
    let mut h = Harness::new(Page::Sync);
    h.page.restore_path = Some(PathBuf::from("/tmp/mine.zalorbak"));
    with_lang(Lang::En, || {
        let shapes = h.settle();
        assert!(
            texts(&shapes)
                .iter()
                .any(|t| t.starts_with("Restore from mine.zalorbak?")),
            "{:?}",
            texts(&shapes)
        );
        assert!(h.actions.is_empty());
        h.scroll_to_end();
        h.click("Restore");
    });
    assert_eq!(
        h.actions,
        [DialogAction::Backup(BackupRequest::Restore {
            path: PathBuf::from("/tmp/mine.zalorbak"),
            password: Password::default(),
        })]
    );
    assert!(h.page.restore_path.is_none());
}

#[test]
fn a_running_job_shows_progress_and_locks_the_buttons() {
    let mut h = Harness::new(Page::Sync);
    h.page.import_path = Some(PathBuf::from("/tmp/zalo.zdb"));
    h.page.key = "k".into();
    h.status = BackupStatus {
        busy: true,
        fraction: Some(0.5),
        step: Some("backup.step_read"),
        outcome: None,
        unowned_history: false,
    };
    with_lang(Lang::En, || {
        h.click("Import messages");
        h.scroll_to_end();
        let shapes = h.settle();
        assert!(
            painted(&shapes, "Reading messages…"),
            "{:?}",
            texts(&shapes)
        );
        h.click("Back up…");
    });
    assert!(h.actions.is_empty());
    assert!(h.page.pending.is_none(), "no file dialog while busy");
}

#[test]
fn imported_history_without_an_owner_is_claimed_only_after_asking() {
    let mut h = Harness::new(Page::Sync);
    with_lang(Lang::En, || {
        let shapes = h.settle();
        assert!(!painted(&shapes, "Add to this account"));
        h.status.unowned_history = true;
        h.click("Add to this account");
        let shapes = h.settle();
        assert!(h.actions.is_empty(), "asked first");
        assert!(painted(&shapes, "Yes, it is mine"), "{:?}", texts(&shapes));
        h.click("Yes, it is mine");
    });
    assert_eq!(
        h.actions,
        [DialogAction::Backup(BackupRequest::ClaimHistory)]
    );
}

#[test]
fn the_offer_to_claim_imported_history_fits_a_finger() {
    let status = BackupStatus {
        unowned_history: true,
        ..BackupStatus::default()
    };
    for claiming in [false, true] {
        let mut page = SettingsState {
            claiming,
            ..SettingsState::default()
        };
        crate::responsive_tests::fits_a_finger("unowned history", |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .show(ui, |ui| backup(ui, &status, &mut page, &mut Vec::new()));
            });
        });
    }
}

#[test]
fn outcomes_are_worded_in_the_current_language() {
    let mut h = Harness::new(Page::Sync);
    let cases = [
        (
            BackupOutcome::Imported {
                messages: 401,
                conversations: 2,
                cut: false,
            },
            "Imported 401 messages in 2 conversations.",
            "Đã nhập 401 tin nhắn trong 2 cuộc trò chuyện.",
        ),
        (
            BackupOutcome::Imported {
                messages: 1,
                conversations: 1,
                cut: true,
            },
            "Imported 1 messages in 1 conversations.\nThe backup holds more than zalor reads from one table (5,000,000 rows): the rest were left out.",
            "Đã nhập 1 tin nhắn trong 1 cuộc trò chuyện.\nBản sao lưu nhiều hơn mức zalor đọc từ một bảng (5.000.000 dòng): phần còn lại bị bỏ qua.",
        ),
        (
            BackupOutcome::Exported,
            "Backup saved.",
            "Đã lưu bản sao lưu.",
        ),
        (
            BackupOutcome::WrongKeyOrFile,
            "That is not a Zalo PC backup, or the key is wrong.",
            "Đây không phải bản sao lưu Zalo PC, hoặc khóa không đúng.",
        ),
    ];
    for (outcome, en, vi) in cases {
        h.status.outcome = Some(outcome);
        let shapes = with_lang(Lang::En, || h.settle());
        assert!(painted(&shapes, en), "{:?}", texts(&shapes));
        let shapes = with_lang(Lang::Vi, || h.settle());
        assert!(painted(&shapes, vi), "{:?}", texts(&shapes));
    }
    h.status.outcome = Some(BackupOutcome::Restored(crate::backup_ui::LeftOut {
        other_accounts: 2,
        history_aside: true,
        account_settings: true,
    }));
    for (lang, words) in [
        (Lang::En, "2 other account(s)"),
        (Lang::Vi, "2 tài khoản khác"),
    ] {
        let shapes = with_lang(lang, || h.settle());
        assert!(
            texts(&shapes).iter().any(|t| t.contains(words)),
            "{:?}",
            texts(&shapes)
        );
    }
}

#[test]
fn the_login_status_uses_the_words_of_the_device() {
    use crate::app_prefs::LoginStorage as At;
    for at in [At::Keyring, At::File, At::FileKeyringUnavailable] {
        let phone = general::login_status(at, true);
        assert!(!phone.contains("keyring"), "{phone}");
        assert_ne!(phone, general::login_status(at, false));
    }
    assert_eq!(
        general::login_status(At::None, true),
        general::login_status(At::None, false)
    );
}

#[test]
fn a_smaller_history_limit_says_what_goes_before_it_applies() {
    let mut h = Harness::new(Page::Storage);
    h.storage.report = Some(report());
    h.prefs.files.history_max_mb = 1024;
    with_lang(Lang::En, || {
        h.settle();
        h.scroll_to_end();
        h.click("1 GB");
        let shapes = h.click("256 MB");
        assert!(
            painted(&shapes, "Remove older messages?"),
            "{:?}",
            texts(&shapes)
        );
        assert_eq!(h.prefs.files.history_max_mb, 1024, "not yet");
        h.click("Cancel");
        assert_eq!(h.prefs.files.history_max_mb, 1024);
        h.click("1 GB");
        h.click("256 MB");
        h.click("Apply limit");
        assert_eq!(h.prefs.files.history_max_mb, 256);
        // A larger one removes nothing.
        h.click("256 MB");
        h.click("4 GB");
        assert_eq!(h.prefs.files.history_max_mb, 4096);
    });
}

#[test]
fn limits_the_history_disagrees_with_are_asked_about() {
    let mut h = Harness::new(Page::Storage);
    let kept = HistoryKeep {
        max_mb: 4096,
        max_days: 0,
    };
    let mut report = report();
    report.history_ask = Some(HistoryAsk::Differs(kept));
    h.storage.report = Some(report);
    h.prefs.files.history_max_mb = 256;
    with_lang(Lang::En, || {
        h.settle();
        h.scroll_to_end();
        let shapes = h.click("Use the limits shown");
        assert!(
            painted(&shapes, "Remove older messages?"),
            "{:?}",
            texts(&shapes)
        );
        h.click("Cancel");
        h.click("Keep the history's limits");
        assert_eq!(h.prefs.files.history_max_mb, 4096);
    });
}

/// The two exports are easy to take for each other: each page leads to the other.
#[test]
fn the_export_and_the_backup_pages_lead_to_each_other() {
    let mut h = Harness::new(Page::Sync);
    with_lang(Lang::En, || {
        h.settle();
        h.scroll_to_end();
        h.click("Export chats");
        assert_eq!(h.dialog, Some(Dialog::Settings(Page::Storage)));
        assert_eq!(h.page.query, "");
        h.scroll_to_end();
        h.click("Back up and restore");
        assert_eq!(h.dialog, Some(Dialog::Settings(Page::Sync)));
    });
}
