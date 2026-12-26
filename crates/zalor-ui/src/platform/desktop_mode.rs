//! What desktop windows, mice, styluses and hardware keyboards ask of the app on Android: the
//! shape of the mouse's pointer, which winit does not set there, the list of the system's
//! keyboard shortcut helper (Meta+/), and what a stylus does beyond a finger (`Pen`). Nothing here
//! names a chat.

use std::sync::{Arc, Mutex, PoisonError};

use egui::{Context, CursorIcon, Key, KeyboardShortcut, Modifiers};

use crate::i18n::t;
use crate::keymap::{self, Keys};
use crate::platform::pointer::kind;
use crate::shortcuts::{self, Scope};

/// `android.view.PointerIcon`'s constant for egui's cursor.
pub(crate) fn pointer_icon(cursor: CursorIcon) -> i32 {
    use CursorIcon as C;
    match cursor {
        C::Default => 1000,
        C::None => 0,
        C::ContextMenu => 1001,
        C::PointingHand => 1002,
        C::Help => 1003,
        C::Progress | C::Wait => 1004,
        C::Cell => 1006,
        C::Crosshair => 1007,
        C::Text => 1008,
        C::VerticalText => 1009,
        C::Alias => 1010,
        C::Copy => 1011,
        C::NoDrop | C::NotAllowed => 1012,
        C::AllScroll | C::Move => 1013,
        C::ResizeHorizontal | C::ResizeColumn | C::ResizeEast | C::ResizeWest => 1014,
        C::ResizeVertical | C::ResizeRow | C::ResizeNorth | C::ResizeSouth => 1015,
        C::ResizeNeSw | C::ResizeNorthEast | C::ResizeSouthWest => 1016,
        C::ResizeNwSe | C::ResizeNorthWest | C::ResizeSouthEast => 1017,
        C::ZoomIn => 1018,
        C::ZoomOut => 1019,
        C::Grab => 1020,
        C::Grabbing => 1021,
    }
}

/// How far a stylus moves over the field being typed in before it is writing and not tapping,
/// in points.
pub(crate) const WRITING_SLOP: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PenAction {
    Hover,
    HoverExit,
    Down,
    Move,
    Up,
    Cancel,
}

/// One motion of a stylus or its eraser (winit's `StylusMotion`), in the window's pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PenMotion {
    pub action: PenAction,
    pub id: i32,
    /// The barrel button is held.
    pub button: bool,
    pub eraser: bool,
    pub x: f32,
    pub y: f32,
}

/// What a stylus does beyond a finger. A plain tip, and the eraser (zalor erases nothing), stay
/// touches, so that lists scroll and buttons press as ever. Hovering moves the pointer, a tap
/// with the barrel button is a right click, and writing over the field being typed in asks for
/// Android's handwriting.
#[derive(Default)]
pub(crate) struct Pen {
    /// The stylus down with its button held.
    clicking: Option<i32>,
    /// The stylus down on the field: its id and where it landed.
    writing: Option<(i32, f32, f32)>,
    /// The field being typed in, in pixels, and how far counts as writing.
    field: Option<(egui::Rect, f32)>,
}

/// What to do about one motion.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Answer {
    /// The motion is the pen's own: no touch follows.
    pub taken: bool,
    /// Pointer events to hand on, as `pointer::Raw`'s kind, place and button.
    pub send: Vec<(i32, f32, f32, i32)>,
    /// Hovering not yet drawn is dropped first: it would come after this touch.
    pub retract: bool,
    /// Ask for handwriting.
    pub handwrite: bool,
}

impl Pen {
    /// The field being typed in (not a password's), as the last frame had it.
    pub fn set_field(&mut self, field: Option<(egui::Rect, f32)>) {
        self.field = field;
    }

    pub fn motion(&mut self, m: PenMotion) -> Answer {
        let mut answer = Answer::default();
        let mine = self.clicking == Some(m.id);
        match m.action {
            PenAction::Hover | PenAction::HoverExit => {
                answer.taken = true;
                let kind = if m.action == PenAction::Hover {
                    kind::MOUSE_MOVE
                } else {
                    kind::MOUSE_GONE
                };
                answer.send.push((kind, m.x, m.y, 0));
            }
            PenAction::Down if m.button => {
                self.clicking = Some(m.id);
                answer.taken = true;
                answer.send.push((kind::MOUSE_DOWN, m.x, m.y, 1));
            }
            PenAction::Down => {
                answer.retract = true;
                let on_field = self
                    .field
                    .is_some_and(|(at, _)| at.contains(egui::pos2(m.x, m.y)));
                self.writing = (on_field && !m.eraser).then_some((m.id, m.x, m.y));
            }
            PenAction::Move if mine => {
                answer.taken = true;
                answer.send.push((kind::MOUSE_MOVE, m.x, m.y, 0));
            }
            PenAction::Move => {
                if let (Some((id, x, y)), Some((_, slop))) = (self.writing, self.field)
                    && id == m.id
                    && (m.x - x).hypot(m.y - y) > slop
                {
                    self.writing = None;
                    answer.handwrite = true;
                }
            }
            PenAction::Up | PenAction::Cancel => {
                self.writing = None;
                if mine {
                    self.clicking = None;
                    answer.taken = true;
                    // Cancelled: the button comes up far from where it went down, so that
                    // nothing is clicked.
                    let (x, y) = if m.action == PenAction::Up {
                        (m.x, m.y)
                    } else {
                        (-1.0, -1.0)
                    };
                    answer.send.push((kind::MOUSE_UP, x, y, 1));
                }
            }
        }
        answer
    }
}

/// The keys the user chose, as the last frame had them.
static KEYS: Mutex<Option<Arc<Keys>>> = Mutex::new(None);

/// Keeps the chosen keys where the activity's thread can read them.
pub(crate) fn note_keys(ctx: &Context) {
    let keys = keymap::current(ctx);
    *KEYS.lock().unwrap_or_else(PoisonError::into_inner) = Some(keys);
}

/// `android.view.KeyEvent`'s key code, for the keys a shortcut can have.
fn keycode(key: Key) -> Option<i32> {
    // Letters, digits and function keys are numbered in a row, as in egui.
    let after = |first: Key| i32::try_from(key as usize - first as usize).ok();
    if (Key::A as usize..=Key::Z as usize).contains(&(key as usize)) {
        return after(Key::A).map(|n| 29 + n);
    }
    if (Key::Num0 as usize..=Key::Num9 as usize).contains(&(key as usize)) {
        return after(Key::Num0).map(|n| 7 + n);
    }
    if (Key::F1 as usize..=Key::F12 as usize).contains(&(key as usize)) {
        return after(Key::F1).map(|n| 131 + n);
    }
    Some(match key {
        Key::ArrowUp => 19,
        Key::ArrowDown => 20,
        Key::ArrowLeft => 21,
        Key::ArrowRight => 22,
        Key::Comma => 55,
        Key::Period => 56,
        Key::Tab => 61,
        Key::Space => 62,
        Key::Enter => 66,
        Key::Backspace => 67,
        Key::Minus => 69,
        Key::Equals => 70,
        Key::Slash => 76,
        Key::Plus => 81,
        Key::PageUp => 92,
        Key::PageDown => 93,
        Key::Escape => 111,
        _ => return None,
    })
}

/// `android.view.KeyEvent`'s meta state for the held keys.
fn meta(modifiers: Modifiers) -> i32 {
    let mut state = 0;
    if modifiers.ctrl || modifiers.command {
        state |= 0x1000;
    }
    if modifiers.shift {
        state |= 0x1;
    }
    if modifiers.alt {
        state |= 0x2;
    }
    state
}

fn row(group: &str, label: &str, shortcut: KeyboardShortcut) -> Option<String> {
    let code = keycode(shortcut.logical_key)?;
    let meta = meta(shortcut.modifiers);
    Some(format!("{group}\u{1f}{label}\u{1f}{code}\u{1f}{meta}"))
}

/// The helper's lines, `group`, `label`, key code and meta state, parted by U+001F
/// (`KeyboardHelp.java`). The same list as the app's own help (Ctrl+/).
fn rows(keys: &Keys) -> Vec<String> {
    let bindings = keymap::bindings(false, keys);
    let mut out = Vec::new();
    for scope in [
        Scope::Global,
        Scope::Composer,
        Scope::InChatSearch,
        Scope::Viewer,
    ] {
        let group = t(scope.label_key());
        out.extend(
            shortcuts::listed(&bindings, scope, true)
                .iter()
                .filter_map(|b| row(group, shortcuts::label(b.action), b.shortcut)),
        );
    }
    out
}

/// `KeyboardHelp.nativeRows`, on the activity's main thread.
#[cfg(target_os = "android")]
#[expect(unsafe_code, reason = "Java finds native methods by their symbol")]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_tnowad_zalor_KeyboardHelp_nativeRows<'local>(
    mut env: jni::EnvUnowned<'local>,
    _class: jni::objects::JClass<'local>,
) -> jni::objects::JObjectArray<'local, jni::objects::JString<'local>> {
    let keys = KEYS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or_default();
    let rows = rows(&keys);
    env.with_env(
        |env| -> jni::errors::Result<jni::objects::JObjectArray<'local, jni::objects::JString>> {
            let empty = env.new_string("")?;
            let array = env.new_object_type_array::<jni::objects::JString>(rows.len(), &empty)?;
            for (at, text) in rows.iter().enumerate() {
                let text = env.new_string(text)?;
                array.set_element(env, at, &text)?;
                env.delete_local_ref(text);
            }
            Ok(array)
        },
    )
    .resolve::<crate::jni_policy::Quiet>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_helper_lists_the_keys_android_can_name() {
        let rows = rows(&Keys::default());
        let field = |r: &String, at: usize| r.split('\u{1f}').nth(at).map(str::to_owned);
        // Ctrl+K opens the palette, Ctrl+Shift+M the unread chats.
        for (code, meta) in [("39", "4096"), ("41", "4097")] {
            assert!(
                rows.iter().any(|r| field(r, 2).as_deref() == Some(code)
                    && field(r, 3).as_deref() == Some(meta)),
                "{code} {meta}"
            );
        }
        let label = t("shortcuts.open_window");
        assert!(rows.iter().all(|r| field(r, 1).as_deref() != Some(label)));
        assert!(rows.iter().all(|r| r.split('\u{1f}').count() == 4));
    }

    #[test]
    fn every_default_key_has_an_android_code() {
        for b in shortcuts::BINDINGS {
            assert!(keycode(b.shortcut.logical_key).is_some(), "{:?}", b.action);
        }
        assert_eq!(keycode(Key::Z), Some(54));
        assert_eq!(keycode(Key::Num9), Some(16));
        assert_eq!(keycode(Key::F3), Some(133));
    }

    fn motion(pen: &mut Pen, action: PenAction, button: bool, x: f32) -> Answer {
        pen.motion(PenMotion {
            action,
            id: 3,
            button,
            eraser: false,
            x,
            y: 10.0,
        })
    }

    #[test]
    fn a_plain_tip_stays_a_touch_and_the_barrel_button_right_clicks() {
        let mut pen = Pen::default();
        let down = motion(&mut pen, PenAction::Down, false, 5.0);
        assert!(!down.taken && down.retract && down.send.is_empty());
        assert!(!motion(&mut pen, PenAction::Move, false, 90.0).taken);
        assert!(!motion(&mut pen, PenAction::Up, false, 90.0).taken);

        let down = motion(&mut pen, PenAction::Down, true, 5.0);
        assert_eq!(down.send, [(kind::MOUSE_DOWN, 5.0, 10.0, 1)]);
        // The button let go mid-gesture changes nothing.
        assert!(motion(&mut pen, PenAction::Move, false, 6.0).taken);
        let up = motion(&mut pen, PenAction::Up, false, 6.0);
        assert_eq!(up.send, [(kind::MOUSE_UP, 6.0, 10.0, 1)]);
        assert!(up.taken);

        motion(&mut pen, PenAction::Down, true, 5.0);
        let cancelled = motion(&mut pen, PenAction::Cancel, false, 5.0);
        assert_eq!(cancelled.send, [(kind::MOUSE_UP, -1.0, -1.0, 1)]);
    }

    #[test]
    fn hovering_moves_the_pointer_and_leaves() {
        let mut pen = Pen::default();
        let over = motion(&mut pen, PenAction::Hover, false, 5.0);
        assert_eq!(over.send, [(kind::MOUSE_MOVE, 5.0, 10.0, 0)]);
        let gone = motion(&mut pen, PenAction::HoverExit, false, 5.0);
        assert_eq!(gone.send, [(kind::MOUSE_GONE, 5.0, 10.0, 0)]);
    }

    #[test]
    fn writing_over_the_field_asks_for_handwriting_once_and_a_tap_does_not() {
        let mut pen = Pen::default();
        let field = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 40.0));
        pen.set_field(Some((field, 8.0)));
        motion(&mut pen, PenAction::Down, false, 5.0);
        assert!(!motion(&mut pen, PenAction::Move, false, 9.0).handwrite);
        assert!(motion(&mut pen, PenAction::Move, false, 30.0).handwrite);
        assert!(!motion(&mut pen, PenAction::Move, false, 60.0).handwrite);
        // Beside the field, and with no field, a drag only scrolls.
        motion(&mut pen, PenAction::Down, false, 200.0);
        assert!(!motion(&mut pen, PenAction::Move, false, 300.0).handwrite);
        pen.set_field(None);
        motion(&mut pen, PenAction::Down, false, 5.0);
        assert!(!motion(&mut pen, PenAction::Move, false, 30.0).handwrite);
    }

    #[test]
    fn links_fields_and_dividers_shape_the_pointer() {
        assert_eq!(pointer_icon(CursorIcon::PointingHand), 1002);
        assert_eq!(pointer_icon(CursorIcon::Text), 1008);
        assert_eq!(pointer_icon(CursorIcon::ResizeHorizontal), 1014);
    }
}
