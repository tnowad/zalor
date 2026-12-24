//! Headless tests of the components: what they return, their size under a mouse and a finger,
//! and that dialogs fit narrow windows.

use egui::{Context, Event, Id, Pos2, Rect, Ui, Vec2, pos2, vec2};

use super::badge;
use super::button::Button;
use super::dialog::{Choice, ConfirmDialog};
use super::icon_button::IconButton;
use super::list_row::ListRow;
use super::switch::Switch;
use super::tabs;
use super::text_field::TextField;
use super::toast::{SECONDS, Toast};
use crate::input_mode::{self, InputMode};
use crate::{fonts, theme};

struct Bench {
    ctx: Context,
    size: Vec2,
    time: f64,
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
        }
    }

    fn run(&mut self, events: Vec<Event>, mut body: impl FnMut(&mut Ui)) -> egui::FullOutput {
        self.time += 1.0 / 60.0;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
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
            Switch::new(Id::NULL.with("s"), true).show(ui).rect.size(),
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
    assert_eq!(mouse[2], vec2(34.0, 20.0));
    assert!((mouse[3].y - 34.0).abs() < 0.5, "tabs {:?}", mouse[3]);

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
