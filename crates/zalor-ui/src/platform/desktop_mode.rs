//! What desktop windows, mice and hardware keyboards ask of the app on Android: the shape of the
//! mouse's pointer, which winit does not set there, and the list of the system's keyboard
//! shortcut helper (Meta+/). Nothing here names a chat.

use std::sync::{Arc, Mutex, PoisonError};

use egui::{Context, CursorIcon, Key, KeyboardShortcut, Modifiers};

use crate::i18n::t;
use crate::keymap::{self, Keys};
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

    #[test]
    fn links_fields_and_dividers_shape_the_pointer() {
        assert_eq!(pointer_icon(CursorIcon::PointingHand), 1002);
        assert_eq!(pointer_icon(CursorIcon::Text), 1008);
        assert_eq!(pointer_icon(CursorIcon::ResizeHorizontal), 1014);
    }
}
