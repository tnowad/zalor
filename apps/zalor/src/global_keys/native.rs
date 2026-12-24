//! Registered hot keys on Windows and macOS. The manager lives on the main (UI) thread, whose
//! event loop delivers the presses.

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use zalor_ui::ShellSender;
use zalor_ui::desktop_prefs::ShortcutStatus;

use super::{GlobalKey, GlobalKeys};

pub(super) struct Native {
    shell: ShellSender,
    /// The manager and what it has registered, while switched on.
    registered: Option<(GlobalHotKeyManager, Vec<HotKey>)>,
    status: ShortcutStatus,
}

impl Native {
    pub(super) fn new(shell: ShellSender) -> Self {
        Self {
            shell,
            registered: None,
            status: ShortcutStatus::Off,
        }
    }

    fn register(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let manager = GlobalHotKeyManager::new()?;
        let mut hotkeys = Vec::new();
        let mut lines = Vec::new();
        for key in GlobalKey::ALL {
            let hotkey = hotkey(key);
            // Another application may own one of them; the other still works.
            if let Err(e) = manager.register(hotkey) {
                log::warn!("cannot register a global shortcut: {e}");
                continue;
            }
            let chord = if cfg!(target_os = "macos") {
                "⌘⌥"
            } else {
                "Ctrl+Alt+"
            };
            lines.push(format!("{}: {chord}{}", key.description(), key.letter()));
            hotkeys.push(hotkey);
        }
        if hotkeys.is_empty() {
            return Err("every key is taken".into());
        }
        // The handler can be set once per process: it knows both keys, registered or not.
        let shell = self.shell.clone();
        let keys = GlobalKey::ALL.map(|key| (hotkey(key).id(), key));
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed
                && let Some((_, key)) = keys.iter().find(|(id, _)| *id == event.id)
            {
                key.press(&shell, None);
            }
        }));
        self.registered = Some((manager, hotkeys));
        self.status = ShortcutStatus::On(lines);
        Ok(())
    }
}

/// Ctrl+Alt (Cmd+Option) and the key's letter.
fn hotkey(key: GlobalKey) -> HotKey {
    let modifiers = if cfg!(target_os = "macos") {
        Modifiers::SUPER | Modifiers::ALT
    } else {
        Modifiers::CONTROL | Modifiers::ALT
    };
    let code = match key {
        GlobalKey::Show => Code::KeyZ,
        GlobalKey::Mute => Code::KeyM,
    };
    HotKey::new(Some(modifiers), code)
}

impl GlobalKeys for Native {
    fn set(&mut self, on: bool) {
        if on == self.registered.is_some() {
            return;
        }
        if on {
            if let Err(e) = self.register() {
                log::warn!("no global shortcuts: {e}");
                self.status = ShortcutStatus::Unavailable;
            }
        } else if let Some((manager, hotkeys)) = self.registered.take() {
            if let Err(e) = manager.unregister_all(&hotkeys) {
                log::debug!("cannot remove the global shortcuts: {e}");
            }
            self.status = ShortcutStatus::Off;
        }
    }

    fn status(&self) -> ShortcutStatus {
        self.status.clone()
    }
}
