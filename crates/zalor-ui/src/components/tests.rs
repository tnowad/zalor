//! Headless tests of the components: what they return, their size under a mouse and a finger,
//! and that dialogs fit narrow windows.

use egui::{Context, Event, Id, Pos2, Rect, Ui, Vec2, pos2, vec2};

use super::badge;
use super::button::Button;
use super::checkbox::Checkbox;
use super::dialog::{Choice, ConfirmDialog};
use super::dropdown::Dropdown;
use super::icon_button::IconButton;
use super::list_row::ListRow;
use super::radio;
use super::scroll::finger_scroll;
use super::section;
use super::switch::Switch;
use super::tabs;
use super::text_area::TextArea;
use super::text_field::TextField;
use super::toast::{SECONDS, Toast};
use crate::input_mode::{self, InputMode};
use crate::{fonts, theme};

struct Bench {
    ctx: Context,
    size: Vec2,
    time: f64,
    /// Height a soft keyboard covers.
    insets_bottom: f32,
}

impl Bench {
    fn new(width: f32) -> Self {
        let ctx = Context::default();
        fonts::install(&ctx);
        theme::apply(&ctx);
        Self {
            ctx,
            size: vec2(width, 700.0),
            time: 0.0,
            insets_bottom: 0.0,
        }
    }

    fn run(&mut self, events: Vec<Event>, mut body: impl FnMut(&mut Ui)) -> egui::FullOutput {
        self.time += 1.0 / 60.0;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            safe_area_insets: Some(egui::SafeAreaInsets(egui::epaint::MarginF32 {
                left: 0.0,
                right: 0.0,
                top: 0.0,
                bottom: self.insets_bottom,
            })),
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| body(ui));
        output.textures_delta.clear();
        output
    }

    /// Presses and releases the mouse at `at`, running `body` on each frame.
    fn click(&mut self, at: Pos2, mut body: impl FnMut(&mut Ui)) {
        self.run(vec![Event::PointerMoved(at), button(at, true)], &mut body);
        self.run(vec![button(at, false)], &mut body);
    }
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

fn touch(pos: Pos2, phase: egui::TouchPhase) -> Event {
    Event::Touch {
        device_id: egui::TouchDeviceId(0),
        id: egui::TouchId(1),
        phase,
        pos,
        force: None,
    }
}

/// The text shapes, each with where it is painted.
fn texts(output: &egui::FullOutput) -> Vec<(String, Rect)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
        match shape {
            egui::Shape::Text(t) => out.push((
                t.galley.text().to_owned(),
                t.galley.rect.translate(t.pos.to_vec2()),
            )),
            egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for s in &output.shapes {
        walk(&s.shape, &mut out);
    }
    out
}

fn sizes(bench: &mut Bench) -> Vec<Vec2> {
    let mut sizes = Vec::new();
    let mut value = String::new();
    bench.run(Vec::new(), |ui| {
        sizes = vec![
            ui.add(Button::primary("OK")).rect.size(),
            ui.add(IconButton::new(crate::icons::X, "close"))
                .rect
                .size(),
            tab_strip(ui),
            ListRow::new(Id::NULL.with("r"), "Row").show(ui).rect.size(),
            TextField::search("q", &mut value).show(ui).rect.size(),
        ];
    });
    sizes
}

fn tab_strip(ui: &mut Ui) -> Vec2 {
    let top = ui.cursor().min.y;
    let mut current = 0;
    tabs::show(ui, "t", &[(0, "a"), (1, "b")], &mut current);
    vec2(100.0, ui.cursor().min.y - top - ui.spacing().item_spacing.y)
}

#[test]
fn targets_are_compact_with_a_mouse_and_44_under_a_finger() {
    let mut bench = Bench::new(800.0);
    let mouse = sizes(&mut bench);
    assert!((mouse[0].y - 30.0).abs() < 0.5, "button {:?}", mouse[0]);
    assert_eq!(mouse[1], vec2(32.0, 32.0));
    assert!((mouse[2].y - 34.0).abs() < 0.5, "tabs {:?}", mouse[2]);

    input_mode::set(&bench.ctx, InputMode::Touch);
    for size in sizes(&mut bench) {
        assert!(size.x >= 43.5 && size.y >= 43.5, "{size:?}");
    }
}

#[test]
fn a_touch_switches_after_release_and_the_mouse_switches_back() {
    let mut bench = Bench::new(800.0);
    bench.run(Vec::new(), |_| {});
    let mode = |bench: &Bench| input_mode::mode(&bench.ctx);
    assert_eq!(mode(&bench), InputMode::Mouse);
    let at = pos2(100.0, 100.0);
    bench.run(
        vec![
            touch(at, egui::TouchPhase::Start),
            Event::PointerMoved(at),
            button(at, true),
        ],
        |_| {},
    );
    // Nothing moves under the finger.
    assert_eq!(mode(&bench), InputMode::Mouse);
    bench.run(
        vec![
            touch(at, egui::TouchPhase::End),
            button(at, false),
            Event::PointerGone,
        ],
        |_| {},
    );
    assert_eq!(mode(&bench), InputMode::Touch);
    bench.run(Vec::new(), |_| {});
    assert_eq!(mode(&bench), InputMode::Touch);
    bench.run(vec![Event::PointerMoved(pos2(120.0, 100.0))], |_| {});
    assert_eq!(mode(&bench), InputMode::Mouse);
}

#[test]
fn badge_caps() {
    assert_eq!(badge::label(5, badge::CAP_CHAT_LIST), "5");
    assert_eq!(badge::label(6, badge::CAP_CHAT_LIST), "5+");
    assert_eq!(badge::label(99, badge::CAP_DEFAULT), "99");
    assert_eq!(badge::label(100, badge::CAP_DEFAULT), "99+");
}

#[test]
fn a_tab_click_changes_the_choice() {
    let mut bench = Bench::new(400.0);
    let mut current = 0;
    let mut second = Pos2::ZERO;
    let mut body = |ui: &mut Ui| {
        tabs::show(ui, "t", &[(0, "One"), (1, "Two")], &mut current);
    };
    let output = bench.run(Vec::new(), &mut body);
    for (text, rect) in texts(&output) {
        if text == "Two" {
            second = rect.center();
        }
    }
    bench.click(second, &mut body);
    assert_eq!(current, 1);
}

#[test]
fn a_trailing_button_takes_its_click_from_the_row() {
    let mut bench = Bench::new(400.0);
    let (mut rows, mut buttons) = (0, 0);
    let mut body = |ui: &mut Ui| {
        let row = ListRow::new(Id::NULL.with("r"), "Name")
            .subtitle("line")
            .show_with(ui, |ui| {
                let b = ui.add(Button::secondary("Add"));
                buttons += i32::from(b.clicked());
            });
        rows += i32::from(row.clicked());
    };
    bench.run(Vec::new(), &mut body);
    bench.run(Vec::new(), &mut body);
    let mut first = Pos2::ZERO;
    for (text, rect) in texts(&bench.run(Vec::new(), &mut body)) {
        if text == "Add" {
            first = rect.center();
        }
    }
    // The row's text area, left of the button.
    let second = pos2(110.0, first.y);
    bench.click(first, &mut body);
    bench.click(second, &mut body);
    assert_eq!((buttons, rows), (1, 1));
}

#[test]
fn the_clear_button_empties_a_search_field() {
    let mut bench = Bench::new(400.0);
    let mut value = "abc".to_owned();
    let mut at = Pos2::ZERO;
    let mut body = |ui: &mut Ui| {
        TextField::search("q", &mut value).show(ui);
    };
    for (text, rect) in texts(&bench.run(Vec::new(), &mut body)) {
        if text == crate::icons::X {
            at = rect.center();
        }
    }
    bench.click(at, &mut body);
    assert_eq!(value, "");
}

#[test]
fn a_toast_leaves_by_itself() {
    let mut bench = Bench::new(400.0);
    let mut toast = Toast::default();
    toast.say("saved", 0.0);
    bench.run(Vec::new(), |ui| toast.show(ui.ctx(), "t"));
    assert!(toast.is_showing());
    bench.time = SECONDS + 1.0;
    bench.run(Vec::new(), |ui| toast.show(ui.ctx(), "t"));
    assert!(!toast.is_showing());
}

const TITLE: &str = "A dialog title much too long for the narrowest phone to show in full";
const BODY: &str = "A body with enough words that it has to wrap onto several lines in a narrow \
                    window, and a fixed column wider than a phone.";

fn confirm(ui: &mut Ui, choice: &mut Option<Choice>) {
    let (got, ()) = ConfirmDialog::new("d", TITLE, "Delete it")
        .danger()
        .show(ui.ctx(), |ui| {
            crate::modal::max_width(ui, 368.0);
            ui.label(BODY);
        });
    *choice = got.or(*choice);
}

#[test]
fn dialogs_fit_phones_and_desktops() {
    for (width, touch) in [
        (320.0, true),
        (360.0, true),
        (360.0, false),
        (600.0, false),
        (1280.0, false),
    ] {
        let mut bench = Bench::new(width);
        if touch {
            input_mode::set(&bench.ctx, InputMode::Touch);
        }
        let mut choice = None;
        let mut output = None;
        for _ in 0..3 {
            output = Some(bench.run(Vec::new(), |ui| confirm(ui, &mut choice)));
        }
        let texts = texts(&output.unwrap());
        for (text, rect) in &texts {
            assert!(
                rect.min.x >= -0.5 && rect.max.x <= width + 0.5,
                "{width}: {text:?} at {rect:?}"
            );
        }
        let find = |want: &str| {
            texts
                .iter()
                .find(|(text, _)| text == want)
                .unwrap_or_else(|| panic!("{width}: {want:?} in {texts:?}"))
                .1
        };
        let body = find(BODY);
        let confirm_at = find("Delete it").center();
        if width < 600.0 {
            // A sheet: the body starts at the window's own padding.
            assert!((body.min.x - 16.0).abs() < 1.0, "{width}: {body:?}");
            assert!(find(TITLE).min.y < 48.0, "the sheet starts at the top");
        } else {
            let left = (width - 400.0) / 2.0;
            assert!((body.min.x - left - 16.0).abs() < 1.0, "{width}: {body:?}");
        }
        bench.click(confirm_at, |ui| confirm(ui, &mut choice));
        assert_eq!(choice, Some(Choice::Confirm), "{width}");
    }
}

const LONG_CONFIRM: &str = "Xóa toàn bộ lịch sử trò chuyện và rời khỏi nhóm này ngay";

#[test]
fn a_footer_with_long_labels_stacks_instead_of_overflowing() {
    for touch_mode in [false, true] {
        let mut bench = Bench::new(320.0);
        if touch_mode {
            input_mode::set(&bench.ctx, InputMode::Touch);
        }
        let mut choice = None;
        let mut body = |ui: &mut Ui| {
            let (got, ()) = ConfirmDialog::new("d", "Title", LONG_CONFIRM).show(ui.ctx(), |_| {});
            choice = got.or(choice);
        };
        bench.run(Vec::new(), &mut body);
        bench.run(Vec::new(), &mut body);
        let texts = texts(&bench.run(Vec::new(), &mut body));
        let find = |want: &str| texts.iter().find(|(t, _)| t == want).unwrap().1;
        let (confirm, cancel) = (find(LONG_CONFIRM), find("Cancel"));
        for rect in [confirm, cancel] {
            assert!(rect.min.x >= 0.0 && rect.max.x <= 320.0, "{rect:?}");
        }
        assert!(cancel.min.y > confirm.max.y, "{confirm:?} {cancel:?}");
        bench.click(cancel.center(), &mut body);
        assert_eq!(choice, Some(Choice::Cancel));
    }
}

/// A window on its side, and a phone with the keyboard up: the footer is scrolled to.
#[test]
fn a_tall_dialog_scrolls_to_its_footer_in_little_height() {
    for (size, keyboard) in [(vec2(800.0, 360.0), 0.0), (vec2(360.0, 700.0), 320.0)] {
        let mut bench = Bench::new(size.x);
        bench.size = size;
        input_mode::set(&bench.ctx, InputMode::Touch);
        let room = size.y - keyboard;
        let mut choice = None;
        let mut body = |ui: &mut Ui| {
            let (got, ()) = ConfirmDialog::new("d", "Title", "Do it").show(ui.ctx(), |ui| {
                for i in 0..40 {
                    ui.label(format!("line {i}"));
                }
            });
            choice = got.or(choice);
        };
        let mut output = None;
        for i in 0..40 {
            let mut events = vec![Event::PointerMoved(pos2(size.x / 2.0, room / 2.0))];
            if i > 2 {
                events.push(Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, -200.0),
                    source: egui::MouseWheelSource::Unknown,
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            bench.insets_bottom = keyboard;
            output = Some(bench.run(events, &mut body));
        }
        // The wheel counts as the mouse; the finger is what taps.
        input_mode::set(&bench.ctx, InputMode::Touch);
        let at = texts(&output.unwrap())
            .into_iter()
            .find(|(t, _)| t == "Do it")
            .unwrap()
            .1;
        assert!(at.max.y <= room, "{size:?} {keyboard}: {at:?}");
        bench.click(at.center(), &mut body);
        assert_eq!(choice, Some(Choice::Confirm), "{size:?}");
    }
}

#[test]
fn long_tab_labels_and_header_titles_stay_in_their_room() {
    let mut bench = Bench::new(320.0);
    let labels = [
        (0, "Lời mời kết bạn đã nhận"),
        (1, "Lời mời kết bạn đã gửi"),
        (2, "Gợi ý kết bạn"),
    ];
    let title = "Danh sách nhóm và cộng đồng đã tham gia trên tài khoản này";
    let mut current = 0;
    let mut action = Rect::NOTHING;
    let output = bench.run(Vec::new(), |ui| {
        tabs::show(ui, "t", &labels, &mut current);
        section::header(ui, title, |ui| {
            action = ui.add(Button::secondary("Add")).rect;
        });
    });
    let texts = texts(&output);
    let find = |want: &str| texts.iter().find(|(t, _)| t == want).unwrap().1;
    let width = bench.size.x / 3.0;
    for (i, label) in labels.iter().enumerate() {
        let rect = find(label.1);
        assert!(rect.width() <= width, "{i}: {rect:?}");
    }
    assert!(find(title).max.x <= action.min.x, "{action:?}");
    assert!(action.max.x <= 320.0);
}

#[test]
fn hand_painted_controls_have_names_and_take_the_keyboard() {
    let mut bench = Bench::new(400.0);
    bench.ctx.enable_accesskit();
    let mut value = "a".to_owned();
    let mut on = false;
    let mut pressed = 0;
    let mut body = |ui: &mut Ui| {
        pressed += i32::from(
            ui.add(IconButton::new(crate::icons::X, "Dismiss"))
                .clicked(),
        );
        ListRow::new(Id::NULL.with("r"), "Name")
            .subtitle("line")
            .show(ui);
        let id = Id::NULL.with("s");
        if Switch::new(id, on).show_row(ui, "Sounds", None).clicked() {
            on = !on;
        }
        tabs::show(ui, "t", &[(0, "One")], &mut 0);
        TextField::search("q", &mut value).show(ui);
    };
    let update = bench
        .run(Vec::new(), &mut body)
        .platform_output
        .accesskit_update;
    let names: Vec<String> = update
        .unwrap()
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label().map(str::to_owned))
        .collect();
    for name in ["Dismiss", "Name, line", "Sounds", "One", "Clear"] {
        assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
    }
    // Tab to the icon button and press it, then to the switch.
    let key = |key| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    bench.run(vec![key(egui::Key::Tab)], &mut body);
    bench.run(vec![key(egui::Key::Enter)], &mut body);
    bench.run(vec![key(egui::Key::Tab)], &mut body);
    bench.run(vec![key(egui::Key::Tab)], &mut body);
    bench.run(vec![key(egui::Key::Space)], &mut body);
    assert_eq!((pressed, on), (1, true));
}

#[test]
fn a_switch_row_wraps_and_toggles_from_its_text() {
    let mut bench = Bench::new(320.0);
    let label = "Tự động chuyển tin nhắn thoại thành văn bản khi nhận được";
    let mut clicks = 0;
    let mut height = 0.0;
    let mut body = |ui: &mut Ui| {
        let r =
            Switch::new(Id::NULL.with("s"), false).show_row(ui, label, Some("Một lời giải thích"));
        height = r.rect.height();
        clicks += i32::from(r.clicked());
    };
    let output = bench.run(Vec::new(), &mut body);
    let text = texts(&output)
        .into_iter()
        .find(|(t, _)| t == label)
        .unwrap()
        .1;
    assert!(text.max.x <= 320.0 - 34.0, "{text:?}");
    bench.click(text.center(), &mut body);
    assert_eq!(clicks, 1);
    assert!(height > 44.0, "{height}");
}

#[test]
fn boxes_radios_and_dropdowns_are_finger_sized_and_named() {
    let mut bench = Bench::new(320.0);
    bench.ctx.enable_accesskit();
    input_mode::set(&bench.ctx, InputMode::Touch);
    let mut sizes = Vec::new();
    let mut choice = 1;
    let update = bench
        .run(Vec::new(), |ui| {
            let id = Id::NULL.with("c");
            let boxed = Checkbox::new(id, true, "Box").hide_label().show(ui);
            let row = Checkbox::new(id.with(1), false, "Row box").show_row(ui, Some("hint"));
            let top = ui.cursor().min.y;
            radio::show(ui, "r", &[(1, "First"), (2, "Second")], &mut choice);
            let group = ui.cursor().min.y - top;
            let top = ui.cursor().min.y;
            Dropdown::new("d", "Theme").show(ui, &[(1, "Light")], &mut choice);
            let drop = ui.cursor().min.y - top;
            sizes = vec![
                boxed.rect.width(),
                boxed.rect.height(),
                row.rect.height(),
                group / 2.0,
                drop,
            ];
        })
        .platform_output
        .accesskit_update;
    assert!(sizes.iter().all(|s| *s >= 43.5), "{sizes:?}");
    let names: Vec<String> = update
        .unwrap()
        .nodes
        .iter()
        .filter_map(|(_, node)| node.label().map(str::to_owned))
        .collect();
    for name in ["Box", "Row box", "First", "Second", "Theme"] {
        assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
    }
}

#[test]
fn a_dropdown_picks_by_pointer_and_by_keyboard() {
    let mut bench = Bench::new(320.0);
    let mut current = 1;
    let mut body = |ui: &mut Ui| {
        let options = [(1, "Light"), (2, "Dark"), (3, "System")];
        Dropdown::new("d", "Theme").show(ui, &options, &mut current);
    };
    let at = |output: &egui::FullOutput, want: &str| {
        texts(output)
            .into_iter()
            .find(|(t, _)| t == want)
            .map(|(_, r)| r.center())
    };
    let closed = at(&bench.run(Vec::new(), &mut body), "Light").unwrap();
    bench.click(closed, &mut body);
    bench.run(Vec::new(), &mut body);
    let dark = at(&bench.run(Vec::new(), &mut body), "Dark").unwrap();
    bench.click(dark, &mut body);
    let output = bench.run(Vec::new(), &mut body);
    assert!(at(&output, "System").is_none(), "closed again");
    let key = |key| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    // Focus it, open it, step down and take it.
    bench.run(vec![key(egui::Key::Tab)], &mut body);
    bench.run(vec![key(egui::Key::Enter)], &mut body);
    bench.run(Vec::new(), &mut body);
    bench.run(Vec::new(), &mut body);
    bench.run(vec![key(egui::Key::ArrowDown)], &mut body);
    bench.run(Vec::new(), &mut body);
    bench.run(vec![key(egui::Key::Enter)], &mut body);
    bench.run(Vec::new(), &mut body);
    let output = bench.run(Vec::new(), &mut body);
    assert!(at(&output, "Light").is_none(), "closed by the key too");
    // The keyboard is back on the button: Enter opens the list again.
    bench.run(vec![key(egui::Key::Enter)], &mut body);
    bench.run(Vec::new(), &mut body);
    let output = bench.run(Vec::new(), &mut body);
    assert!(at(&output, "Light").is_some(), "open again");
    assert_eq!(current, 3);
}

#[test]
fn a_radio_click_and_a_checkbox_click_are_reported() {
    let mut bench = Bench::new(400.0);
    let (mut current, mut ticks) = (1, 0);
    let mut body = |ui: &mut Ui| {
        radio::show(ui, "r", &[(1, "One"), (2, "Two")], &mut current);
        let id = Id::NULL.with("c");
        ticks += i32::from(Checkbox::new(id, false, "Tick").show(ui).clicked());
    };
    let output = bench.run(Vec::new(), &mut body);
    let texts = texts(&output);
    let find = |want: &str| texts.iter().find(|(t, _)| t == want).unwrap().1.center();
    bench.click(find("Two"), &mut body);
    bench.click(find("Tick"), &mut body);
    assert_eq!((current, ticks), (2, 1));
}

/// What a scroll area under test did with a first finger drag.
#[derive(Default)]
struct Scrolled {
    outer: Vec2,
    inner: Vec2,
    slider: f32,
}

#[derive(Clone, Copy)]
enum Inside {
    Labels,
    Horizontal,
    Nested,
    Slider,
}

/// Drags a finger from `from` by `delta` over areas that have never seen a touch.
fn first_drag(inside: Inside, from: Pos2, delta: Vec2) -> Scrolled {
    let mut bench = Bench::new(400.0);
    let mut seen = Scrolled::default();
    let mut value = 0.0_f32;
    let mut body = |ui: &mut Ui| {
        let lines = |ui: &mut Ui| {
            for i in 0..60 {
                ui.label(format!("line {i}"));
            }
        };
        let outer = egui::ScrollArea::vertical()
            .max_height(300.0)
            .show(ui, |ui| {
                match inside {
                    Inside::Labels => {}
                    Inside::Horizontal => {
                        let area = egui::ScrollArea::horizontal().show(ui, |ui| {
                            ui.horizontal(|ui| {
                                for i in 0..60 {
                                    ui.label(format!("column {i}"));
                                }
                            });
                        });
                        finger_scroll(ui, &area);
                        seen.inner = area.state.unclamped_offset();
                    }
                    Inside::Nested => {
                        let area = egui::ScrollArea::vertical()
                            .id_salt("inner")
                            .max_height(100.0)
                            .show(ui, lines);
                        finger_scroll(ui, &area);
                        seen.inner = area.state.unclamped_offset();
                    }
                    Inside::Slider => {
                        ui.spacing_mut().slider_width = 300.0;
                        ui.add(egui::Slider::new(&mut value, 0.0..=100.0).show_value(false));
                    }
                }
                lines(ui);
            });
        finger_scroll(ui, &outer);
        seen.outer = outer.state.unclamped_offset();
    };
    bench.run(Vec::new(), &mut body);
    bench.run(Vec::new(), &mut body);
    let start = touch(from, egui::TouchPhase::Start);
    bench.run(
        vec![start, Event::PointerMoved(from), button(from, true)],
        &mut body,
    );
    let mut at = from;
    for _ in 0..8 {
        at += delta / 8.0;
        let moved = touch(at, egui::TouchPhase::Move);
        bench.run(vec![moved, Event::PointerMoved(at)], &mut body);
    }
    bench.run(
        vec![
            touch(at, egui::TouchPhase::End),
            button(at, false),
            Event::PointerGone,
        ],
        &mut body,
    );
    seen.slider = value;
    seen
}

#[test]
fn a_first_drag_goes_to_the_innermost_area_or_the_control_under_it() {
    let labels = first_drag(Inside::Labels, pos2(60.0, 200.0), vec2(0.0, -120.0));
    assert!(labels.outer.y > 60.0, "{}", labels.outer);

    let across = first_drag(Inside::Horizontal, pos2(200.0, 16.0), vec2(-150.0, 0.0));
    assert!(across.inner.x > 60.0, "{}", across.inner);

    let nested = first_drag(Inside::Nested, pos2(60.0, 80.0), vec2(0.0, -60.0));
    assert!(nested.inner.y > 30.0, "{}", nested.inner);
    assert!(nested.outer.y.abs() < 1.0, "{}", nested.outer);

    let slider = first_drag(Inside::Slider, pos2(50.0, 16.0), vec2(150.0, -40.0));
    assert!(slider.slider > 30.0, "{}", slider.slider);
    assert!(slider.outer.y.abs() < 1.0, "{}", slider.outer);
}

/// A tap whose press and release arrive in one frame leaves nothing dragged: the content would
/// follow the pointer afterwards.
#[test]
fn a_tap_within_one_frame_leaves_nothing_dragged() {
    let mut bench = Bench::new(400.0);
    let mut body = |ui: &mut Ui| {
        let area = egui::ScrollArea::vertical()
            .max_height(300.0)
            .show(ui, |ui| {
                for i in 0..60 {
                    ui.label(format!("line {i}"));
                }
            });
        finger_scroll(ui, &area);
    };
    bench.run(Vec::new(), &mut body);
    bench.run(Vec::new(), &mut body);
    let at = pos2(60.0, 200.0);
    bench.run(
        vec![
            touch(at, egui::TouchPhase::Start),
            Event::PointerMoved(at),
            button(at, true),
            touch(at, egui::TouchPhase::End),
            button(at, false),
            Event::PointerGone,
        ],
        &mut body,
    );
    bench.run(Vec::new(), &mut body);
    assert_eq!(bench.ctx.dragged_id(), None);
}

#[test]
fn what_follows_a_field_in_a_row_starts_after_its_box() {
    let mut bench = Bench::new(320.0);
    let mut value = String::new();
    let mut next = Rect::NOTHING;
    bench.run(Vec::new(), |ui| {
        ui.horizontal(|ui| {
            let left = ui.cursor().min.x;
            TextField::new("a", &mut value).width(60.0).show(ui);
            next = ui.button("b").rect;
            assert!(next.min.x >= left + 60.0, "{next:?}");
        });
    });
    assert!(next.is_positive());
}

#[test]
fn a_text_area_is_named_tagged_counted_and_grows() {
    let mut bench = Bench::new(320.0);
    bench.ctx.enable_accesskit();
    let mut value = "abc".to_owned();
    let mut height = 0.0;
    let mut body = |ui: &mut Ui| {
        let top = ui.cursor().top();
        let field = TextArea::new("note", "Note text", &mut value)
            .char_limit(200)
            .counter()
            .show(ui);
        assert_eq!(
            crate::keyboard::of(ui.ctx(), field.id),
            crate::keyboard::Kind::Text
        );
        height = ui.cursor().top() - top;
    };
    let output = bench.run(Vec::new(), &mut body);
    let update = output.platform_output.accesskit_update.clone().unwrap();
    assert!(
        update
            .nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Note text")
                && node.role() == egui::accesskit::Role::MultilineTextInput)
    );
    assert!(texts(&output).iter().any(|(t, _)| t == "3/200"));
    let short = height;
    value = "line\n".repeat(12);
    let mut body = |ui: &mut Ui| {
        let top = ui.cursor().top();
        TextArea::new("note", "Note text", &mut value).show(ui);
        height = ui.cursor().top() - top;
    };
    bench.run(Vec::new(), &mut body);
    bench.run(Vec::new(), &mut body);
    assert!(height > short, "{height} <= {short}");
}

#[test]
fn a_scrolling_strip_brings_the_current_tab_into_view() {
    let mut bench = Bench::new(320.0);
    let entries = [
        (0, "a", "Friends", false),
        (1, "b", "Groups and communities", false),
        (2, "c", "Friend requests", true),
        (3, "d", "Group invitations", false),
        (4, "e", "Official Accounts", false),
    ];
    let mut current = 4;
    let mut body = |ui: &mut Ui| {
        tabs::show_scrolling(ui, "strip", &entries, &mut current);
    };
    for _ in 0..40 {
        bench.run(Vec::new(), &mut body);
    }
    let output = bench.run(Vec::new(), &mut body);
    let (_, last) = texts(&output)
        .into_iter()
        .find(|(t, _)| t == "Official Accounts")
        .unwrap();
    assert!(last.min.x >= 0.0 && last.max.x <= 320.0, "{last:?}");
}

#[test]
fn a_one_letter_box_is_a_finger_wide_and_keeps_to_itself() {
    const LABELS: [&str; 12] = ["i", "l", "1", ".", "i", "l", "1", ".", "i", "l", "1", "."];
    let mut bench = Bench::new(320.0);
    let row = |bench: &mut Bench| {
        let mut rects = Vec::new();
        bench.run(Vec::new(), |ui| {
            rects.clear();
            ui.horizontal_wrapped(|ui| {
                for (i, label) in LABELS.into_iter().enumerate() {
                    let id = Id::NULL.with(("narrow", i));
                    let response = if i % 2 == 0 {
                        Checkbox::new(id, false, label).show(ui)
                    } else {
                        radio::Radio::new(id, false, label).show(ui)
                    };
                    rects.push(response.rect);
                }
            });
        });
        rects
    };
    let mouse = row(&mut bench);
    assert!(mouse.iter().all(|r| r.width() < 43.5), "{mouse:?}");

    input_mode::set(&bench.ctx, InputMode::Touch);
    let rects = row(&mut bench);
    for (i, rect) in rects.iter().enumerate() {
        assert!(rect.width() >= 43.5 && rect.height() >= 43.5, "{rect:?}");
        assert!(rect.max.x <= 320.5, "{rect:?}");
        for other in &rects[i + 1..] {
            let shared = rect.intersect(*other);
            assert!(!shared.is_positive(), "{rect:?} {other:?}");
        }
    }
    assert!(rects[11].min.y > rects[0].min.y, "the row wraps: {rects:?}");
}

/// A menu longer than egui's 400 points for a popup is shown whole where the window has room.
#[test]
fn a_long_menu_is_shown_whole_in_a_tall_window() {
    let ctx = egui::Context::default();
    crate::fonts::install(&ctx);
    crate::theme::apply(&ctx);
    let mut last = egui::Rect::NOTHING;
    let mut clip = egui::Rect::NOTHING;
    for _ in 0..3 {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(360.0, 800.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            egui::Area::new(egui::Id::unique("menu"))
                .fixed_pos(egui::pos2(0.0, 0.0))
                .show(ui.ctx(), |ui| {
                    crate::components::menu_body(ui, |ui| {
                        for i in 0..24 {
                            last = ui.button(format!("Item {i}")).rect;
                            clip = ui.clip_rect();
                        }
                    });
                });
        });
        out.textures_delta.clear();
    }
    assert!(
        last.bottom() > 420.0 && clip.contains(last.center()),
        "{last} {clip}"
    );
}

/// What a dialog with one field says when Enter ends the typing in it.
fn enter_in_a_dialog(submits: bool, danger: bool) -> Option<Choice> {
    let mut bench = Bench::new(600.0);
    let mut value = String::new();
    let mut said = None;
    let mut frame = |bench: &mut Bench, events: Vec<Event>| {
        bench.run(events, |ui| {
            let mut dialog = ConfirmDialog::new("d", "Title", "Save");
            if danger {
                dialog = dialog.danger();
            }
            let (choice, ()) = dialog.show(ui.ctx(), |ui| {
                let mut field = TextField::new("f", &mut value).autofocus();
                if submits {
                    field = field.submits();
                }
                field.show(ui);
            });
            said = said.or(choice);
        });
    };
    for _ in 0..3 {
        frame(&mut bench, Vec::new());
    }
    // The field has the keyboard without a click.
    frame(&mut bench, vec![Event::Text("x".to_owned())]);
    let enter = Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut bench, vec![enter]);
    assert_eq!(value, "x");
    said
}

#[test]
fn enter_presses_the_main_button_but_never_one_that_removes() {
    assert_eq!(enter_in_a_dialog(true, false), Some(Choice::Confirm));
    assert_eq!(enter_in_a_dialog(false, false), None);
    assert_eq!(enter_in_a_dialog(true, true), None);
}
