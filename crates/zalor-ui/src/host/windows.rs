//! Separate windows for chats, where the platform offers them (a large Android screen): the app
//! only asks. Each draws its chat on a surface, as a bubble does.

use zalor_model::ConvId;

/// The platform's side.
pub trait ChatWindows: Send + Sync {
    /// Whether the screen is one to open a window on now.
    fn offered(&self) -> bool;
    /// Opens the window of this chat, or brings it forward. Only the ids travel.
    fn open(&self, account: &str, conv: &str);
}

#[cfg(not(test))]
static WINDOWS: std::sync::OnceLock<Box<dyn ChatWindows>> = std::sync::OnceLock::new();

/// Says who opens chat windows. The first counts.
#[cfg(not(test))]
pub fn set_chat_windows(windows: Box<dyn ChatWindows>) {
    let _ = WINDOWS.set(windows);
}

#[cfg(not(test))]
fn with<T>(f: impl FnOnce(&dyn ChatWindows) -> T) -> Option<T> {
    WINDOWS.get().map(|windows| f(windows.as_ref()))
}

// Of one test's thread: tests run side by side.
#[cfg(test)]
thread_local! {
    static WINDOWS: std::cell::RefCell<Option<Box<dyn ChatWindows>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub fn set_chat_windows(windows: Box<dyn ChatWindows>) {
    WINDOWS.set(Some(windows));
}

#[cfg(test)]
fn with<T>(f: impl FnOnce(&dyn ChatWindows) -> T) -> Option<T> {
    WINDOWS.with_borrow(|windows| windows.as_deref().map(f))
}

pub(crate) fn offered() -> bool {
    with(|windows| windows.offered()).unwrap_or(false)
}

pub(crate) fn open(account: &str, conv: &ConvId) {
    with(|windows| windows.open(account, conv.as_str()));
}
