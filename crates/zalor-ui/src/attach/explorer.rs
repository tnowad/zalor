//! Files copied in Windows Explorer. They are on the clipboard as a list of files (`CF_HDROP`),
//! with no text and no picture, so egui sends no paste: it only keeps the press of the paste keys
//! to itself. The release still arrives, and a release without a press says a paste was asked for.

use egui::{Event, Key};

/// Which of the keys that can ask for a paste were seen going down.
#[derive(Default)]
pub(super) struct PasteKeys {
    down: [bool; 3],
}

impl PasteKeys {
    /// Whether these events release a paste key whose press egui kept: Ctrl+V, Shift+Insert or
    /// the Paste key.
    pub(super) fn pasted(&mut self, events: &[Event]) -> bool {
        let mut pasted = false;
        for event in events {
            let Event::Key { key, pressed, .. } = event else {
                continue;
            };
            let at = match key {
                Key::V => 0,
                Key::Insert => 1,
                Key::Paste => 2,
                _ => continue,
            };
            pasted |= !*pressed && !self.down[at];
            self.down[at] = *pressed;
        }
        pasted
    }
}

/// The files on the clipboard; none anywhere but on Windows, where other paths carry them.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn files_copied() -> Vec<std::path::PathBuf> {
    #[cfg(windows)]
    {
        /// More than anyone selects by hand; another program fills the clipboard.
        const MOST: usize = 1000;
        let mut files = arboard::Clipboard::new()
            .and_then(|mut clipboard| clipboard.get().file_list())
            .unwrap_or_default();
        files.truncate(MOST);
        files
    }
    #[cfg(not(windows))]
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn only_a_release_without_a_press_is_a_paste() {
        let mut keys = PasteKeys::default();
        // Typing a "v", over two frames.
        assert!(!keys.pasted(&[key(Key::V, true)]));
        assert!(!keys.pasted(&[key(Key::V, false)]));
        // Ctrl+V: egui keeps the press.
        assert!(keys.pasted(&[key(Key::V, false)]));
        assert!(keys.pasted(&[key(Key::Insert, false)]));
        assert!(!keys.pasted(&[key(Key::A, false), Event::Paste("chữ".into())]));
    }
}
