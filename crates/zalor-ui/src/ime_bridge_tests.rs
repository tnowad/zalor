//! The bridge against a real egui `TextEdit`, with [`Keyboard`] standing in for the Java
//! `Editable` and the input method working on it.

use egui::{Event, Key, RawInput};

use super::*;

/// A field on the screen and the `Editable` mirroring it.
struct Field {
    ctx: egui::Context,
    bridge: Bridge,
    text: String,
    multiline: bool,
    password: bool,
    /// What the field says of itself, each pass.
    kind: Option<Kind>,
    /// Text kept out of the field to make the app change it, and whether Enter was seen.
    sent: Vec<String>,
    keyboard: Keyboard,
}

/// The Java side: an `Editable` with a selection in UTF-16 units.
#[derive(Default)]
struct Keyboard {
    epoch: u32,
    units: Vec<u16>,
    selection: (usize, usize),
    restarts: usize,
    shown: bool,
    kind: Kind,
}

impl Keyboard {
    fn text(&self) -> String {
        String::from_utf16(&self.units).unwrap()
    }

    fn obey(&mut self, command: &ToJava) {
        if let ToJava::Start { kind, .. } = command {
            self.kind = *kind;
        }
        match command {
            ToJava::Start { epoch, state, .. } | ToJava::Select { epoch, state } => {
                self.restarts += usize::from(matches!(command, ToJava::Start { .. }));
                self.epoch = *epoch;
                self.units = state.text.encode_utf16().collect();
                let (a, b) = state.utf16_selection();
                self.selection = (a.try_into().unwrap(), b.try_into().unwrap());
                self.shown = true;
            }
            ToJava::Stop => self.shown = false,
        }
    }

    fn report(&self) -> FromJava {
        FromJava::State {
            epoch: self.epoch,
            state: Snapshot::from_utf16(
                self.text(),
                self.selection.0.try_into().unwrap(),
                self.selection.1.try_into().unwrap(),
            ),
        }
    }

    /// `deleteSurroundingText(back, 0)` then `commitText(insert)`, which is how Telex and VNI
    /// put a mark on what was already typed, and how autocorrect replaces a word.
    fn replace(&mut self, back: usize, insert: &str) {
        let (start, end) = self.selection;
        let from = start - back;
        let insert: Vec<u16> = insert.encode_utf16().collect();
        let cursor = from + insert.len();
        self.units.splice(from..end, insert);
        self.selection = (cursor, cursor);
    }
}

impl Field {
    fn new(text: &str, multiline: bool, password: bool) -> Self {
        let mut field = Self {
            ctx: egui::Context::default(),
            bridge: Bridge::default(),
            text: text.to_owned(),
            multiline,
            password,
            kind: None,
            sent: Vec::new(),
            keyboard: Keyboard::default(),
        };
        field.frame();
        field.frame();
        field
    }

    fn frame(&mut self) {
        self.frame_with(Vec::new());
    }

    fn frame_with(&mut self, mut events: Vec<Event>) {
        self.bridge.before_frame(&mut events);
        let input = RawInput {
            events,
            ..RawInput::default()
        };
        let (text, multiline, password, sent) = (
            &mut self.text,
            self.multiline,
            self.password,
            &mut self.sent,
        );
        let (kind, bridge, keyboard) = (self.kind, &mut self.bridge, &mut self.keyboard);
        let mut output = self.ctx.clone().run_ui(input, |ui| {
            // Like the composer: Enter is taken before the text edit and sends.
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Enter)) {
                sent.push(std::mem::take(text));
            }
            let edit = if multiline {
                egui::TextEdit::multiline(text)
            } else {
                egui::TextEdit::singleline(text).password(password)
            };
            let response = ui.add(edit.id(egui::Id::unique("field")));
            if !response.has_focus() {
                response.request_focus();
            }
            if let Some(kind) = kind {
                keyboard::set(&response, kind);
            }
            // Like the Android shell: after the fields, in the same pass.
            let ime = ui.output(|o| o.ime.clone());
            if let Some(command) = bridge.after_frame(ui.ctx(), ime.as_ref()) {
                keyboard.obey(&command);
            }
        });
        output.textures_delta.clear();
    }

    /// The keyboard reports and a few frames pass.
    fn settle(&mut self) {
        let report = self.keyboard.report();
        self.bridge.receive(report);
        for _ in 0..3 {
            self.frame();
        }
        assert!(!self.bridge.has_pending());
    }

    fn type_step(&mut self, back: usize, insert: &str) {
        self.keyboard.replace(back, insert);
        self.settle();
        assert_eq!(self.text, self.keyboard.text());
    }

    fn cursor(&self) -> (usize, usize) {
        let range = TextEditState::load(&self.ctx, Id::unique("field"))
            .and_then(|s| s.cursor.char_range())
            .unwrap();
        let [a, b] = range.sorted_cursors();
        (a.index.0, b.index.0)
    }
}

#[test]
fn telex_composes_vietnamese() {
    // "Tieesng Vieejt ddaay" as a Telex keyboard rewrites it, keystroke by keystroke.
    let mut field = Field::new("", true, false);
    for (back, insert) in [
        (0, "T"),
        (0, "i"),
        (0, "e"),
        (1, "ê"),
        (1, "ế"),
        (0, "n"),
        (0, "g"),
        (0, " "),
        (0, "V"),
        (0, "i"),
        (0, "e"),
        (1, "ê"),
        (0, "t"),
        (2, "ệt"),
        (0, " "),
        (0, "d"),
        (1, "đ"),
        (0, "a"),
        (1, "â"),
        (0, "y"),
    ] {
        field.type_step(back, insert);
    }
    assert_eq!(field.text, "Tiếng Việt đây");
    // Only the field's own start: typing never restarts the keyboard.
    assert_eq!(field.keyboard.restarts, 1);
}

#[test]
fn vni_and_composing_text() {
    // "Ngu7o71i" in VNI, the whole word rewritten as composing text each time.
    let mut field = Field::new("", false, false);
    let mut held = 0;
    for word in ["N", "Ng", "Ngu", "Ngư", "Ngưo", "Ngươ", "Người"] {
        field.type_step(held, word);
        held = word.encode_utf16().count();
    }
    assert_eq!(field.text, "Người");
}

#[test]
fn autocorrect_swipe_and_emoji() {
    let mut field = Field::new("", true, false);
    field.type_step(0, "xin chao");
    field.type_step(4, "chào ");
    field.type_step(0, "😀 👨‍👩‍👧");
    field.type_step(0, " bạn");
    assert_eq!(field.text, "xin chào 😀 👨‍👩‍👧 bạn");
    // Delete the last word, then one unit pair of the emoji sequence.
    field.type_step(4, "");
    field.type_step(2, "");
    assert_eq!(field.text, "xin chào 😀 👨‍👩‍");
    assert_eq!(field.keyboard.restarts, 1);
}

#[test]
fn several_edits_between_frames_arrive_as_one() {
    let mut field = Field::new("", false, false);
    for (back, insert) in [(0, "a"), (1, "â"), (0, "n"), (2, "ấn")] {
        field.keyboard.replace(back, insert);
        let report = field.keyboard.report();
        field.bridge.receive(report);
    }
    field.frame();
    assert_eq!(field.text, "ấn");
}

#[test]
fn editing_in_the_middle_of_existing_text() {
    let mut field = Field::new("ban khoe", false, false);
    // The keyboard starts with the field's text, the cursor where egui has it.
    assert_eq!(field.keyboard.text(), "ban khoe");
    // Tap after "ban": the app moves its cursor, the keyboard is told without a restart.
    let mut state = TextEditState::load(&field.ctx, Id::unique("field")).unwrap();
    state
        .cursor
        .set_char_range(Some(CCursorRange::one(CCursor::new(3))));
    state.store(&field.ctx, Id::unique("field"));
    field.frame();
    assert_eq!(field.keyboard.selection, (3, 3));
    assert_eq!(field.keyboard.restarts, 1);
    field.type_step(2, "ạn");
    assert_eq!(field.text, "bạn khoe");
    assert_eq!(field.cursor(), (3, 3));
}

#[test]
fn the_keyboard_moves_the_cursor_and_selects() {
    let mut field = Field::new("một hai ba", false, false);
    field.keyboard.selection = (4, 4);
    field.settle();
    assert_eq!(field.cursor(), (4, 4));
    field.keyboard.selection = (4, 7);
    field.settle();
    assert_eq!(field.cursor(), (4, 7));
    // Typing over the selection, then deleting a selection.
    field.type_step(0, "2");
    assert_eq!(field.text, "một 2 ba");
    field.keyboard.selection = (0, 4);
    field.settle();
    field.type_step(0, "");
    assert_eq!(field.text, "2 ba");
    // An edit that leaves the cursor before what it inserted.
    field.keyboard.units = "(2 ba".encode_utf16().collect();
    field.keyboard.selection = (0, 0);
    field.settle();
    assert_eq!(field.text, "(2 ba");
    assert_eq!(field.cursor(), (0, 0));
}

#[test]
fn enter_sends_what_was_typed_and_restarts_the_keyboard() {
    let mut field = Field::new("", true, false);
    field.keyboard.replace(0, "chào");
    let report = field.keyboard.report();
    let epoch = field.keyboard.epoch;
    field.bridge.receive(report);
    field.bridge.receive(FromJava::Key {
        epoch,
        key: Key::Enter,
    });
    for _ in 0..4 {
        field.frame();
    }
    assert_eq!(field.sent, ["chào"]);
    assert_eq!(field.text, "");
    assert_eq!(field.keyboard.text(), "");
    assert_eq!(field.keyboard.restarts, 2);
    // A late report about the text that was sent does not bring it back.
    field.bridge.receive(FromJava::State {
        epoch,
        state: Snapshot::from_utf16("chào!".into(), 5, 5),
    });
    field.frame();
    assert_eq!(field.text, "");
    field.type_step(0, "tiếp");
}

#[test]
fn password_fields_work_without_surrounding_text() {
    let mut field = Field::new("ab", false, true);
    assert_eq!(field.keyboard.text(), "");
    field.keyboard.replace(0, "cd");
    field.settle();
    field.keyboard.replace(1, "e");
    field.settle();
    assert_eq!(field.text, "abce");
    // Backspace past what the Editable holds comes as a key.
    field.keyboard.replace(2, "");
    field.settle();
    let epoch = field.keyboard.epoch;
    field.bridge.receive(FromJava::Key {
        epoch,
        key: Key::Backspace,
    });
    field.frame();
    assert_eq!(field.text, "a");
}

#[test]
fn a_very_long_text_does_not_restart_the_keyboard() {
    let long = "đường dài ".repeat(600);
    let mut field = Field::new(&long, true, false);
    for c in ["a", "b", "c", " ", "d"] {
        field.keyboard.replace(0, c);
        field.settle();
    }
    field.keyboard.replace(2, "Đ");
    field.settle();
    assert_eq!(field.text, format!("{long}abcĐ"));
    assert_eq!(field.keyboard.restarts, 1);
}

#[test]
fn losing_focus_stops_the_keyboard() {
    let mut field = Field::new("x", false, false);
    assert!(field.keyboard.shown);
    let command = field.bridge.after_frame(&field.ctx, None).unwrap();
    assert!(command == ToJava::Stop);
}

#[test]
fn java_offsets_count_utf16_units() {
    let state = Snapshot::from_utf16("a😀ộ".into(), 4, 3);
    assert_eq!((state.start, state.end), ("a😀".len(), "a😀ộ".len()));
    assert_eq!(state.utf16_selection(), (3, 4));
}

#[test]
fn a_selection_in_a_password_is_what_the_keyboard_deletes() {
    let mut field = Field::new("", false, true);
    field.keyboard.replace(0, "abcd");
    field.settle();
    // The user selects "bc"; the Editable knows nothing of it.
    let mut state = TextEditState::load(&field.ctx, Id::unique("field")).unwrap();
    state
        .cursor
        .set_char_range(Some(CCursorRange::two(CCursor::new(1), CCursor::new(3))));
    state.store(&field.ctx, Id::unique("field"));
    field.frame();
    field.frame();
    // The keyboard started again empty, so backspace arrives as a key.
    assert_eq!(field.keyboard.text(), "");
    let epoch = field.keyboard.epoch;
    field.bridge.receive(FromJava::Key {
        epoch,
        key: Key::Backspace,
    });
    field.frame();
    field.frame();
    assert_eq!(field.text, "ad");
}

#[test]
fn a_selection_the_keyboard_made_in_a_password_does_not_restart_it() {
    let mut field = Field::new("", false, true);
    field.keyboard.replace(0, "abcd");
    field.settle();
    // Swiping on backspace: select, then delete the selection.
    field.keyboard.selection = (2, 4);
    field.settle();
    assert_eq!(field.keyboard.restarts, 1);
    field.keyboard.replace(0, "");
    field.settle();
    assert_eq!(field.text, "ab");
}

#[test]
fn a_new_line_from_the_keyboard_stays_in_a_message_without_a_restart() {
    let mut field = Field::new("", true, false);
    field.kind = Some(Kind::Message);
    field.frame();
    assert_eq!(field.keyboard.kind, Kind::Message);
    let restarts = field.keyboard.restarts;
    // `ImeView` puts Return into a message's `Editable` as text.
    field.type_step(0, "một");
    field.type_step(0, "\n");
    field.type_step(0, "hai");
    assert_eq!(field.text, "một\nhai");
    assert!(field.sent.is_empty());
    assert_eq!(field.keyboard.restarts, restarts);
}

#[test]
fn the_keyboard_is_told_what_a_field_takes() {
    let mut field = Field::new("", false, false);
    assert_eq!(field.keyboard.kind, Kind::Text);
    field.kind = Some(Kind::Phone);
    field.frame();
    assert_eq!(field.keyboard.kind, Kind::Phone);
    field.type_step(0, "09");
    // Another field may get the same id and say nothing.
    field.kind = None;
    field.frame();
    assert_eq!(field.keyboard.kind, Kind::Text);
}
