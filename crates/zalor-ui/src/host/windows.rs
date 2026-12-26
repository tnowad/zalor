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

/// The chats that have a window now, by its surface.
#[cfg(not(test))]
fn held<T>(f: impl FnOnce(&mut Vec<(u64, ConvId)>) -> T) -> T {
    static HELD: std::sync::Mutex<Vec<(u64, ConvId)>> = std::sync::Mutex::new(Vec::new());
    f(&mut HELD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner))
}

#[cfg(test)]
fn held<T>(f: impl FnOnce(&mut Vec<(u64, ConvId)>) -> T) -> T {
    thread_local! {
        static HELD: std::cell::RefCell<Vec<(u64, ConvId)>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }
    HELD.with_borrow_mut(f)
}

/// The window of surface `id` shows `conv`.
#[cfg(any(target_os = "android", test))]
pub(super) fn holds(id: u64, conv: &ConvId) {
    held(|held| held.push((id, conv.clone())));
}

/// Surface `id` is gone, a window or not.
#[cfg(any(target_os = "android", test))]
pub(super) fn dropped(id: u64) {
    held(|held| held.retain(|(of, _)| *of != id));
}

/// Whether `conv` has a window: its one message box is there.
pub(crate) fn has(conv: &ConvId) -> bool {
    held(|held| held.iter().any(|(_, of)| of == conv))
}

pub(crate) fn offered() -> bool {
    with(|windows| windows.offered()).unwrap_or(false)
}

pub(crate) fn open(account: &str, conv: &ConvId) {
    with(|windows| windows.open(account, conv.as_str()));
}
