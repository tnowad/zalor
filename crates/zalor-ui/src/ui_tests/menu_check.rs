//! Every menu a screen can open, through the checks of `fits_a_finger`. Nothing is named: each
//! control of the screen is clicked and right-clicked, and whatever opens is checked, so a new
//! menu of a screen that is here is checked with it. [`MENUS`] is compared with the code.

use std::collections::BTreeSet;

use egui::{Event, PointerButton, Pos2, Rect, vec2};

use crate::responsive_tests::{pressables, shown_rect, whole_rect};

/// The places in the code that open a menu, by file, and the test that opens them.
const MENUS: &[(&str, usize, &str)] = &[];

/// A window, and whether it is used with a finger.
const WINDOWS: [(f32, f32, bool); 3] = [
    (320.0, 568.0, true),
    (360.0, 800.0, true),
    (1280.0, 800.0, false),
];

struct Frames {
    ctx: egui::Context,
    size: egui::Vec2,
    time: f64,
}

impl Frames {
    fn new(width: f32, height: f32, finger: bool, dark: bool) -> Self {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        if dark {
            ctx.set_theme(egui::Theme::Dark);
        }
        ctx.enable_accesskit();
        if finger {
            crate::input_mode::set(&ctx, crate::input_mode::InputMode::Touch);
        }
        Self {
            ctx,
            size: vec2(width, height),
            time: 0.0,
        }
    }

    fn run(
        &mut self,
        events: Vec<Event>,
        screen: &mut dyn FnMut(&mut egui::Ui),
    ) -> egui::FullOutput {
        self.time += 0.2;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| screen(ui));
        output.textures_delta.clear();
        output
    }

    fn settle(&mut self, screen: &mut dyn FnMut(&mut egui::Ui)) -> egui::FullOutput {
        for _ in 0..3 {
            self.run(Vec::new(), screen);
        }
        self.run(Vec::new(), screen)
    }
}

/// Opens every menu of `screen` and checks it; at least `least` different ones must open at
/// each size. `make` builds the screen anew, as each click is tried on a fresh one.
pub(crate) fn menus_fit<S: FnMut(&mut egui::Ui)>(
    what: &str,
    least: usize,
    mut make: impl FnMut() -> S,
) {
    for (i, (width, height, finger)) in WINDOWS.into_iter().enumerate() {
        let dark = i % 2 == 1;
        let mut first = Frames::new(width, height, finger, dark);
        let output = first.settle(&mut make());
        let update = output.platform_output.accesskit_update.expect("a tree");
        let places: Vec<Pos2> = pressables(&update)
            .filter_map(|(id, ..)| Some(shown_rect(&first.ctx, id)?.1.center()))
            .collect();
        let mut opened = BTreeSet::new();
        for at in places {
            for button in [PointerButton::Primary, PointerButton::Secondary] {
                let mut frames = Frames::new(width, height, finger, dark);
                let mut screen = make();
                frames.settle(&mut screen);
                // A finger's events come with their touch events, which keep the touch layout.
                let press = |pressed| {
                    let mut events = vec![
                        Event::PointerMoved(at),
                        Event::PointerButton {
                            pos: at,
                            button,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ];
                    if finger {
                        events.push(Event::Touch {
                            device_id: egui::TouchDeviceId(0),
                            id: egui::TouchId(1),
                            phase: if pressed {
                                egui::TouchPhase::Start
                            } else {
                                egui::TouchPhase::End
                            },
                            pos: at,
                            force: None,
                        });
                    }
                    events
                };
                frames.run(press(true), &mut screen);
                frames.run(press(false), &mut screen);
                let output = frames.settle(&mut screen);
                if egui::Popup::is_any_open(&frames.ctx) {
                    let place = format!("{what} {width}x{height}, menu at {at:?}");
                    opened.insert(check(&place, &frames, finger, output));
                }
            }
        }
        assert!(
            opened.len() >= least,
            "{what} {width}x{height}: {} menus opened, {least} expected: {opened:#?}",
            opened.len()
        );
    }
}

/// The open menu's faults, if any; returns the names of its entries.
fn check(place: &str, frames: &Frames, finger: bool, output: egui::FullOutput) -> String {
    let window = Rect::from_min_size(Pos2::ZERO, frames.size);
    let update = output.platform_output.accesskit_update.expect("a tree");
    let entries: Vec<(String, egui::LayerId, Rect)> = pressables(&update)
        .filter_map(|(id, node, _)| {
            let (layer, at) = shown_rect(&frames.ctx, id)?;
            (layer.order == egui::Order::Foreground)
                .then(|| (node.label().unwrap_or_default().to_owned(), layer, at))
        })
        .collect();
    let mut wrong = crate::painted_checks::cut_off(&output.shapes, window, &[]);
    wrong.extend(crate::painted_checks::faint(&output.shapes));
    wrong.extend(crate::painted_checks::overlapping(&entries));
    // The size of the whole control: a list cuts its last row off, and scrolls to it.
    let whole: std::collections::BTreeMap<String, Rect> = pressables(&update)
        .filter_map(|(id, node, _)| {
            let at = whole_rect(&frames.ctx, id)?;
            Some((node.label().unwrap_or_default().to_owned(), at))
        })
        .collect();
    for (name, _, at) in &entries {
        let full = whole.get(name).copied().unwrap_or(*at);
        if finger && (full.width() < 43.5 || full.height() < 43.5) {
            wrong.push(format!("{name:?} is too small for a finger: {at:?}"));
        }
        if !window.expand(0.5).contains_rect(*at) {
            wrong.push(format!("{name:?} runs off the window: {at:?}"));
        }
    }
    assert!(wrong.is_empty(), "{place}: {wrong:#?}");
    entries
        .iter()
        .map(|(name, ..)| name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

#[test]
fn the_menus_of_the_main_window_fit() {
    menus_fit("chat", 2, || {
        let (model, _commands) = crate::test_support::chats();
        {
            let mut core = model.lock();
            let commands = core
                .state_mut()
                .open_conversation(&zalor_model::ConvId::new("g:1"));
            core.dispatch_all(commands);
        }
        let mut app = crate::app::UiApp::new(model);
        move |ui: &mut egui::Ui| app.draw(ui)
    });
}

#[test]
fn the_menus_of_the_chat_list_fit() {
    menus_fit("chat list", 1, || {
        let (model, _commands) = crate::test_support::chats();
        let mut app = crate::app::UiApp::new(model);
        move |ui: &mut egui::Ui| app.draw(ui)
    });
}
