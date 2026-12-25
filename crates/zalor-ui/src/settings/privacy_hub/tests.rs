use std::sync::Arc;

use egui::{Event, Pos2, Rect, vec2};
use zalor_model::storage::StorageReport;
use zalor_model::{Account, ClientEvent, State, UserId};

use super::*;
use crate::i18n::{Lang, with_lang};
use crate::snapshot_tests::look_at;

fn state() -> State {
    let mut state = State::new();
    state.apply(ClientEvent::LoggedIn(Account {
        user_id: UserId::new("me"),
        display_name: "Me".into(),
        phone: None,
        avatar_url: None,
    }));
    state
}

fn status() -> StorageStatus {
    StorageStatus {
        report: Some(StorageReport {
            history: 2 << 20,
            history_messages: 2 << 20,
            history_synced: 1 << 20,
            chat_data: 5 << 20,
            cache: 7 << 20,
            ..StorageReport::default()
        }),
        ..StorageStatus::default()
    }
}

struct Bench {
    ctx: egui::Context,
    time: f64,
    state: State,
    status: StorageStatus,
    page: DataState,
    actions: Vec<DialogAction>,
}

impl Bench {
    fn new() -> Self {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        Self {
            ctx,
            time: 0.0,
            state: state(),
            status: status(),
            page: DataState::default(),
            actions: Vec::new(),
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> Vec<(String, Pos2)> {
        self.time += 0.05;
        let input = egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 1200.0))),
            time: Some(self.time),
            ..Default::default()
        };
        let ctx = self.ctx.clone();
        let mut out = ctx.run_ui(input, |ui| {
            data(
                ui,
                &self.state,
                &self.status,
                &mut self.page,
                &mut self.actions,
            );
        });
        out.textures_delta.clear();
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some((
                    t.galley.text().to_owned(),
                    t.pos + t.galley.rect.center().to_vec2(),
                )),
                _ => None,
            })
            .collect()
    }

    /// Clicks the `n`th painted text equal to `label`.
    fn click(&mut self, label: &str, n: usize) {
        let mut shown = Vec::new();
        for _ in 0..4 {
            shown = self.frame(Vec::new());
        }
        let pos = shown
            .iter()
            .filter(|(text, _)| text == label)
            .nth(n)
            .unwrap_or_else(|| panic!("{label:?} #{n} is not painted: {shown:?}"))
            .1;
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(pos)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.frame(Vec::new());
    }

    /// What was asked to be done, besides measuring.
    fn asked(&self) -> Vec<DialogAction> {
        let scan = DialogAction::Storage(StorageJob::Scan);
        self.actions
            .iter()
            .filter(|a| **a != scan)
            .cloned()
            .collect()
    }
}

/// The record of what was removed stays on disk: that is not something left to delete.
#[test]
fn a_deleted_history_shows_as_empty() {
    with_lang(Lang::En, || {
        let mut bench = Bench::new();
        bench.status.report = Some(StorageReport {
            history: 400,
            ..StorageReport::default()
        });
        let shown = bench.frame(Vec::new());
        assert!(shown.iter().any(|(text, _)| text == "Empty"), "{shown:?}");
        bench.click("Delete", 0);
        assert!(bench.page.confirm.is_none());
    });
}

#[test]
fn the_questions_say_what_stays_and_whose_pictures_go() {
    for (lang, restart, others) in [
        (Lang::En, "until you restart zalor", "other accounts"),
        (Lang::Vi, "đến khi bạn mở lại zalor", "tài khoản khác"),
    ] {
        with_lang(lang, || {
            assert!(t("hub.confirm_history").contains(restart));
            assert!(t("hub.confirm_pictures").contains(others));
        });
    }
}

#[test]
fn nothing_is_deleted_without_the_answer() {
    with_lang(Lang::En, || {
        let kinds = [
            (0, StorageJob::ClearHistory),
            (1, StorageJob::ClearDownloads),
            (2, StorageJob::ClearCache),
        ];
        for (row, job) in kinds {
            let mut bench = Bench::new();
            bench.click("Delete", row);
            assert_eq!(bench.asked(), [], "asked first");
            bench.click("Cancel", 0);
            assert_eq!(bench.asked(), []);
            assert!(bench.page.confirm.is_none());
            bench.click("Delete", row);
            // The question's own button is painted last.
            let shown = bench.frame(Vec::new());
            let deletes = shown.iter().filter(|(t, _)| t == "Delete").count();
            bench.click("Delete", deletes - 1);
            assert_eq!(bench.asked(), [DialogAction::Storage(job)]);
        }
    });
}

#[test]
fn the_sizes_are_asked_for_once() {
    let mut bench = Bench::new();
    bench.status = StorageStatus::default();
    bench.frame(Vec::new());
    bench.frame(Vec::new());
    assert_eq!(bench.actions, [DialogAction::Storage(StorageJob::Scan)]);
    // Away from the page and back: what was measured then may not hold now.
    bench.status = status();
    let _ = bench.ctx.run_ui(egui::RawInput::default(), |_| {});
    bench.frame(Vec::new());
    bench.frame(Vec::new());
    assert_eq!(bench.actions.len(), 2);
}

#[test]
fn the_keys_line_says_what_is_known() {
    with_lang(Lang::En, || {
        assert!(keys_line(None).starts_with("Not known yet"));
        assert!(keys_line(Some((0, 0))).starts_with("None of your chats"));
        assert!(keys_line(Some((2, 0))).contains("all of them"));
        assert!(keys_line(Some((3, 1))).contains("in 1 of them"));
        assert_eq!(state().e2ee_summary(), None);
    });
}

#[test]
fn the_translation_permissions_can_be_taken_back() {
    with_lang(Lang::En, || {
        let mut prefs = AppPrefs::default();
        Arc::make_mut(&mut prefs.translate_allowed).insert("u:1".into());
        let mut bench = Bench::new();
        let mut actions = Vec::new();
        let label = "Ask me again in every chat";
        let mut at = None;
        for events in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 3000.0))),
                time: Some(f64::from(events)),
                ..Default::default()
            };
            let mut out = bench.ctx.run_ui(input, |ui| {
                leaves(ui, &bench.state, &mut prefs, true, &mut actions);
            });
            out.textures_delta.clear();
            at = out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == label => {
                    Some(t.pos + t.galley.rect.center().to_vec2())
                }
                _ => None,
            });
        }
        let pos = at.expect("the button");
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let steps = [Event::PointerMoved(pos), button(true), button(false)];
        for (n, event) in (4..).zip(steps) {
            let events = vec![event];
            let input = egui::RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 3000.0))),
                time: Some(2.0 + f64::from(n) / 100.0),
                ..Default::default()
            };
            let mut out = bench.ctx.run_ui(input, |ui| {
                leaves(ui, &bench.state, &mut prefs, true, &mut actions);
            });
            out.textures_delta.clear();
        }
        assert!(prefs.translate_allowed.is_empty());
        bench.actions.clear();
    });
}

/// Every new card, in a page that scrolls as the settings do.
fn whole_page(ui: &mut egui::Ui) {
    let mut prefs = AppPrefs::default();
    let (state, status) = (state(), status());
    let mut page = DataState::default();
    let mut actions = Vec::new();
    egui::ScrollArea::vertical().show(ui, |ui| {
        overview(ui, &state, &prefs, &mut actions);
        devices(ui);
        leaves(ui, &state, &mut prefs, true, &mut actions);
        data(ui, &state, &status, &mut page, &mut actions);
    });
}

#[test]
fn the_new_cards_fit_a_finger() {
    for lang in Lang::ALL {
        with_lang(lang, || {
            crate::responsive_tests::fits_a_finger("privacy", whole_page);
        });
    }
}

/// `ZALOR_SNAPSHOT_DIR=... cargo test -p zalor-ui looks_at_the_privacy_page`: the whole
/// Settings window on the Privacy page, at the top, further down and at the question.
#[test]
fn looks_at_the_privacy_page() {
    for (name, down) in [
        ("privacy-top", 0.0),
        ("privacy-mid", 900.0),
        ("privacy-end", 9000.0),
    ] {
        let mut prefs = AppPrefs::default();
        let mut settings = crate::settings_ui::SettingsState::default();
        let mut dialog = Some(crate::dialogs::Dialog::Settings(Page::Privacy));
        let (state, status) = (state(), status());
        let backup = crate::backup_ui::BackupStatus::default();
        let desktop = crate::desktop_prefs::DesktopInfo::default();
        let video = zalor_model::VideoFeed::default();
        let scroll = move |frame: usize, (w, h): (f32, f32)| {
            let at = Pos2::new(w * 0.7, h * 0.7);
            match frame {
                2 => vec![
                    Event::PointerMoved(at),
                    Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: vec2(0.0, -down),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Wheel,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                _ => Vec::new(),
            }
        };
        look_at(name, &scroll, &mut |ui| {
            let mut extra = crate::dialogs::DialogContext {
                prefs: &mut prefs,
                backup: &backup,
                storage: &status,
                page: &mut settings,
                video: &video,
                desktop: &desktop,
            };
            crate::dialogs::show(ui.ctx(), &mut dialog, &state, &mut extra);
        });
    }
    let (state, status) = (state(), status());
    let mut page = DataState {
        start_over: false,
        drawn: None,
        confirm: Some(Kind::History),
    };
    let mut actions = Vec::new();
    look_at("privacy-confirm", &|_, _| Vec::new(), &mut |ui| {
        data(ui, &state, &status, &mut page, &mut actions);
    });
}

/// On a phone the sections of the page show as titles: pressing one opens it, and a setting
/// the search jumps to opens the section it is in and no other.
#[test]
fn sections_fold_and_a_jump_opens_the_one_it_goes_to() {
    use crate::components::section;
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    let frame = |events: Vec<Event>| {
        let input = egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360.0, 800.0))),
            ..Default::default()
        };
        let mut seen = Vec::new();
        let mut out = ctx.run_ui(input, |ui| {
            section::fold_cards(ui.ctx(), true);
            for (title, inside) in [("First", "one"), ("Second", "two")] {
                section::card(ui, title, |ui| {
                    let label = ui.label(inside);
                    crate::settings_search::scroll_here(ui.ctx(), inside, &label);
                });
            }
            crate::settings_search::arrived(ui.ctx());
        });
        out.textures_delta.clear();
        for shape in &out.shapes {
            if let egui::Shape::Text(t) = &shape.shape {
                seen.push((
                    t.galley.text().to_owned(),
                    t.pos + t.galley.rect.center().to_vec2(),
                ));
            }
        }
        seen
    };
    let painted = |seen: &[(String, Pos2)], text: &str| seen.iter().any(|(s, _)| s == text);
    frame(Vec::new());
    let seen = frame(Vec::new());
    assert!(painted(&seen, "First") && !painted(&seen, "one") && !painted(&seen, "two"));
    crate::settings_search::jump(&ctx, "two");
    frame(Vec::new());
    frame(Vec::new());
    let seen = frame(Vec::new());
    assert!(painted(&seen, "two") && !painted(&seen, "one"), "{seen:?}");
    let first = seen.iter().find(|(s, _)| s == "First").expect("a title").1;
    let button = |pressed| Event::PointerButton {
        pos: first,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(vec![Event::PointerMoved(first), button(true)]);
    frame(vec![button(false)]);
    assert!(painted(&frame(Vec::new()), "one"));
}

/// Offline, or before Zalo answered, the settings cannot be changed, but a folded section of
/// them still opens to show what is there.
#[test]
fn a_folded_section_of_zalo_settings_opens_before_they_are_loaded() {
    use crate::components::section;
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    let state = State::default();
    let mut view = crate::privacy_ui::PrivacyView::default();
    let mut actions = Vec::new();
    let mut frame = |events: Vec<Event>| {
        let input = egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(360.0, 1600.0))),
            ..Default::default()
        };
        let mut seen = Vec::new();
        let mut out = ctx.run_ui(input, |ui| {
            section::fold_cards(ui.ctx(), true);
            crate::privacy_ui::privacy(ui, &state, &mut view, &mut actions);
        });
        out.textures_delta.clear();
        for shape in &out.shapes {
            if let egui::Shape::Text(t) = &shape.shape {
                seen.push((
                    t.galley.text().to_owned(),
                    t.pos + t.galley.rect.center().to_vec2(),
                ));
            }
        }
        seen
    };
    frame(Vec::new());
    let seen = frame(Vec::new());
    let title = crate::i18n::t("privacy.personal");
    let row = crate::i18n::t("privacy.show_status");
    assert!(!seen.iter().any(|(s, _)| s == row));
    let at = seen.iter().find(|(s, _)| s == title).expect("a title").1;
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(vec![Event::PointerMoved(at), button(true)]);
    frame(vec![button(false)]);
    assert!(frame(Vec::new()).iter().any(|(s, _)| s == row));
}
