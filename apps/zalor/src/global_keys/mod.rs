//! Global shortcuts: show zalor, and mute or unmute the running call, while another application
//! has the keyboard. Off until switched on in Settings.
//!
//! - Linux: the `org.freedesktop.portal.GlobalShortcuts` portal (`portal`). The desktop asks
//!   the user and picks the keys; zalor only suggests them. Desktops without the portal (most
//!   X11 window managers) have no global shortcuts.
//! - Windows and macOS: registered hot keys (`native`), with the fixed keys below.

#[cfg(any(windows, target_os = "macos"))]
mod native;
#[cfg(target_os = "linux")]
mod portal;

use zalor_ui::desktop_prefs::ShortcutStatus;
use zalor_ui::{ShellRequest, ShellSender};

/// The two shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlobalKey {
    Show,
    Mute,
}

impl GlobalKey {
    pub const ALL: [Self; 2] = [Self::Show, Self::Mute];

    /// The id the desktop stores the shortcut under.
    pub fn id(self) -> &'static str {
        match self {
            Self::Show => "show",
            Self::Mute => "toggle-call-mute",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.id() == id)
    }

    pub fn description(self) -> &'static str {
        zalor_ui::i18n::t(match self {
            Self::Show => "desktop.shortcut_show",
            Self::Mute => "desktop.shortcut_mute",
        })
    }

    /// The letter of the suggested chord, Ctrl+Alt (Cmd+Option) with it.
    pub fn letter(self) -> char {
        match self {
            Self::Show => 'Z',
            Self::Mute => 'M',
        }
    }

    /// What pressing it does. `token` is the desktop's activation token, if it gave one.
    pub fn press(self, shell: &ShellSender, token: Option<String>) {
        match self {
            Self::Show => shell.send_activated(token, ShellRequest::Raise),
            Self::Mute => shell.send(ShellRequest::ToggleCallMute),
        };
    }
}

/// Something that can register the shortcuts. The app's is from [`system`]; tests use a fake.
pub trait GlobalKeys {
    /// Registers or removes the shortcuts. Call on the main thread; does not block.
    fn set(&mut self, on: bool);

    fn status(&self) -> ShortcutStatus;
}

/// The platform's global shortcuts, or `None` where there are none.
#[allow(clippy::unnecessary_wraps, reason = "None on other systems")]
pub fn system(shell: ShellSender, waker: zalor_ui::Waker) -> Option<Box<dyn GlobalKeys>> {
    #[cfg(target_os = "linux")]
    {
        Some(Box::new(portal::Portal::new(shell, waker)))
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        drop(waker);
        Some(Box::new(native::Native::new(shell)))
    }
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    {
        let _ = (shell, waker);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_asks_the_window_for_the_right_thing() {
        let (shell, requests) = zalor_ui::shell_channel(&zalor_ui::Waker::new());
        for id in ["show", "toggle-call-mute", "something-else"] {
            if let Some(key) = GlobalKey::from_id(id) {
                key.press(&shell, Some("tok".into()));
            }
        }
        assert_eq!(
            requests.try_iter().collect::<Vec<_>>(),
            [
                ShellRequest::ActivationToken("tok".into()),
                ShellRequest::Raise,
                ShellRequest::ToggleCallMute,
            ]
        );
    }
}
