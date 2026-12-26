//! Separate windows for chats, where the platform offers them (a large Android screen): the app
//! only asks. Each draws its chat on a surface, as a bubble does.

use zalor_model::ConvId;

/// The platform's side.
pub trait ChatWindows: Send + Sync {
    /// Whether the screen is one to open a window on now.
    fn offered(&self) -> bool;
    /// Opens the window of this chat, or brings it forward. Only the ids travel. False when
    /// there are as many windows as there may be, which the user has been told.
    fn open(&self, account: &str, conv: &str) -> bool;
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

/// The chats that have a window now, by its surface: the surface, the account and the chat.
type Held = Vec<(u64, String, ConvId)>;

#[cfg(not(test))]
fn held<T>(f: impl FnOnce(&mut Held) -> T) -> T {
    static HELD: std::sync::Mutex<Held> = std::sync::Mutex::new(Vec::new());
    f(&mut HELD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner))
}

#[cfg(test)]
fn held<T>(f: impl FnOnce(&mut Held) -> T) -> T {
    thread_local! {
        static HELD: std::cell::RefCell<Held> = const { std::cell::RefCell::new(Vec::new()) };
    }
    HELD.with_borrow_mut(f)
}

/// The window of surface `id` shows `conv` of `account`.
#[cfg(any(target_os = "android", test))]
pub(crate) fn holds(id: u64, account: &str, conv: &ConvId) {
    held(|held| held.push((id, account.to_owned(), conv.clone())));
}

/// Surface `id` is gone, a window or not.
#[cfg(any(target_os = "android", test))]
pub(crate) fn dropped(id: u64) {
    held(|held| held.retain(|(of, ..)| *of != id));
}

/// Whether `account`'s `conv` has a window: its one message box is there.
pub(crate) fn has(account: &str, conv: &ConvId) -> bool {
    held(|held| {
        held.iter()
            .any(|(_, of, chat)| of == account && chat == conv)
    })
}

pub(crate) fn offered() -> bool {
    with(|windows| windows.offered()).unwrap_or(false)
}

pub(crate) fn open(account: &str, conv: &ConvId) -> bool {
    with(|windows| windows.open(account, conv.as_str())).unwrap_or(false)
}
