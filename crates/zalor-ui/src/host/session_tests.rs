use std::sync::{Arc, Mutex};

use egui::Event;
use zalor_model::app_lock::{LockEntry, LockStore};
use zalor_model::{ClientEvent, ListEvent};

use super::*;
use crate::app_lock_ui;
use crate::app_prefs::AppPrefs;
use crate::ui_tests::perf_tests::{big_conv, model_with};

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<String>>>);

impl Sink {
    fn say(&self, what: String) {
        self.0.lock().unwrap().push(what);
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

impl SurfaceSink for Sink {
    fn keyboard(&mut self, command: KeyboardCommand) {
        self.say(format!("{command:?}"));
    }

    fn reader_tree(&mut self, numbers: &[i32], words: &[&str], _focus: i32) {
        assert_eq!(numbers.len() / 10, words.len() / 3);
        self.say("tree".to_owned());
    }

    fn announce(&mut self, _words: &[String]) {}

    fn shown(&mut self) {
        self.say("shown".to_owned());
    }

    fn close(&mut self, why: Blocked) {
        self.say(format!("close {why:?}"));
    }

    fn failed(&mut self) {
        self.say("failed".to_owned());
    }

    fn backable(&mut self, can: bool) {
        self.say(format!("backable {can}"));
    }

    fn sounding(&mut self, on: bool) {
        self.say(format!("sounding {on}"));
    }

    fn titled(&mut self, name: &str) {
        self.say(format!("titled {name}"));
    }

    fn open_app(&mut self) {
        self.say("open app".to_owned());
    }
}

const GEOMETRY: Geometry = Geometry {
    width: 1080,
    height: 1800,
    density: 2.5,
    screen: (0, 0),
};

fn session() -> (Session, HostPrefs, Sink) {
    app_lock_ui::cover_from_start(&LockStore::default());
    let (model, _commands) = model_with(20);
    model
        .lock()
        .apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
    model.lock().state_mut().close_conversation();
    let prefs = HostPrefs::default();
    prefs.publish(&AppPrefs::default());
    let session = Session::new(model, big_conv(), None, prefs.clone());
    (session, prefs, Sink::default())
}

fn frames(session: &mut Session, sink: &mut Sink, count: usize) {
    for _ in 0..count {
        let mut output = session.frame(GEOMETRY, 4096, sink);
        output.textures_delta.clear();
        session.presented(sink);
    }
}

#[test]
fn the_view_hears_once_that_the_chat_is_drawn_and_that_it_must_close() {
    let (mut session, prefs, mut sink) = session();
    frames(&mut session, &mut sink, 3);
    assert_eq!(sink.take(), ["shown"]);
    let mut lock = LockStore::default();
    lock.set("me", LockEntry::with_iterations("1234", [7; 16], 1));
    prefs.publish(&AppPrefs {
        app_lock: Arc::new(lock),
        ..AppPrefs::default()
    });
    // Also while nothing draws it.
    session.check(&mut sink);
    frames(&mut session, &mut sink, 2);
    assert_eq!(sink.take(), ["close LockSet"]);
}

#[test]
fn the_keyboard_types_into_the_message_box() {
    let (mut session, _prefs, mut sink) = session();
    session.input(SurfaceInput::Focus(true));
    frames(&mut session, &mut sink, 3);
    session
        .ctx()
        .memory_mut(|m| m.request_focus(crate::composer::input_id()));
    frames(&mut session, &mut sink, 3);
    let said = sink.take();
    let start = said
        .iter()
        .find(|s| s.starts_with("Start"))
        .unwrap_or_else(|| panic!("no keyboard asked for: {said:?}"));
    let epoch: i32 = start
        .split("epoch: ")
        .nth(1)
        .and_then(|s| s.split(',').next())
        .and_then(|s| s.parse().ok())
        .expect("an epoch");
    session.input(SurfaceInput::ImeState {
        epoch,
        text: "xin chao".to_owned(),
        start: 8,
        end: 8,
    });
    frames(&mut session, &mut sink, 3);
    assert_eq!(
        session.core().app().composer().typed(&big_conv()),
        "xin chao"
    );
}

#[test]
fn the_first_finger_is_the_pointer_and_a_screen_reader_gets_the_tree() {
    let (mut session, _prefs, mut sink) = session();
    frames(&mut session, &mut sink, 2);
    for (action, finger, x) in [(0, 4, 10.0), (0, 5, 90.0), (2, 4, 10.0), (2, 5, 90.0)] {
        session.input(SurfaceInput::Touch {
            action,
            finger,
            x,
            y: 20.0,
        });
    }
    let buttons: Vec<bool> = session
        .events
        .iter()
        .filter_map(|e| match e {
            Event::PointerButton { pressed, pos, .. } => {
                assert!((pos.x - 4.0).abs() < 0.01, "{pos:?}");
                Some(*pressed)
            }
            _ => None,
        })
        .collect();
    assert_eq!(buttons, [true, false]);
    sink.take();
    session.input(SurfaceInput::Reader(true));
    frames(&mut session, &mut sink, 2);
    assert!(sink.take().contains(&"tree".to_owned()));
}

/// The epoch of the last keyboard start in `said`.
fn started(said: &[String]) -> Option<i32> {
    said.iter()
        .rev()
        .find(|s| s.starts_with("Start"))?
        .split("epoch: ")
        .nth(1)?
        .split(',')
        .next()?
        .parse()
        .ok()
}

#[test]
fn a_surface_that_left_the_screen_starts_the_keyboard_anew() {
    let (mut session, _prefs, mut sink) = session();
    session.input(SurfaceInput::Focus(true));
    frames(&mut session, &mut sink, 3);
    session
        .ctx()
        .memory_mut(|m| m.request_focus(crate::composer::input_id()));
    frames(&mut session, &mut sink, 3);
    let first = started(&sink.take()).expect("a keyboard");
    session.input(SurfaceInput::ImeState {
        epoch: first,
        text: "hello".to_owned(),
        start: 5,
        end: 5,
    });
    frames(&mut session, &mut sink, 3);
    session.out_of_sight();
    sink.take();
    session.input(SurfaceInput::Focus(true));
    frames(&mut session, &mut sink, 3);
    let said = sink.take();
    let again = started(&said).unwrap_or_else(|| panic!("no new start: {said:?}"));
    assert!(again > first);
    assert!(said.iter().any(|s| s.contains("hello")), "{said:?}");
    // What the old editor still reports is not taken.
    session.input(SurfaceInput::ImeState {
        epoch: first,
        text: "x".to_owned(),
        start: 1,
        end: 1,
    });
    frames(&mut session, &mut sink, 3);
    assert_eq!(session.core().app().composer().typed(&big_conv()), "hello");
}

/// Frames of a view `width` pixels wide, then the message box, which must be inside it.
fn box_in_view(session: &mut Session, sink: &mut Sink, geometry: Geometry) -> egui::Rect {
    for _ in 0..4 {
        session.frame(geometry, 4096, sink).textures_delta.clear();
    }
    let ctx = session.ctx().clone();
    let view = ctx.content_rect();
    let input = ctx
        .read_response(crate::composer::input_id())
        .expect("the message box")
        .rect;
    assert!(
        view.expand(0.5).contains_rect(input),
        "{input:?} in {view:?}"
    );
    input
}

#[test]
fn the_users_zoom_reaches_a_surface_also_while_it_is_open() {
    let (mut session, prefs, mut sink) = session();
    session.input(SurfaceInput::Focus(true));
    let width = |session: &Session| session.ctx().content_rect().width();
    box_in_view(&mut session, &mut sink, GEOMETRY);
    assert!((width(&session) - 432.0).abs() < 0.5, "{}", width(&session));
    for zoom in [1.3, 0.8, 1.0] {
        prefs.publish_zoom(zoom);
        box_in_view(&mut session, &mut sink, GEOMETRY);
        assert!((session.ctx().zoom_factor() - zoom).abs() < 0.001);
        assert!(
            (width(&session) - 432.0 / zoom).abs() < 0.5,
            "{}",
            width(&session)
        );
    }
}

#[test]
fn a_small_surface_at_twice_the_size_keeps_its_message_box() {
    let (mut session, prefs, mut sink) = session();
    session.input(SurfaceInput::Focus(true));
    prefs.publish_zoom(2.0);
    // 320 dp wide, and short, as with the keyboard up.
    let small = Geometry {
        width: 800,
        height: 900,
        density: 2.5,
        screen: (0, 0),
    };
    box_in_view(&mut session, &mut sink, small);
    crate::layout::set_system_text_rest(&session.ctx().clone(), 2.0);
    box_in_view(&mut session, &mut sink, small);
}
