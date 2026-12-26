//! What the app asks of the system for files, sharing, links and the clipboard, on a system the
//! desktop code paths do not cover (Android, implemented in `apps/zalor-android`).
//!
//! An app that needs it calls [`set_platform`] before the UI starts. Where none is set (desktop,
//! web) every screen keeps its own way. Results come back through [`deliver`].
//!
//! The rules for what other apps send in (URIs, names, text) live here too, so that they are
//! tested on the desktop.

#[cfg(any(target_os = "android", test))]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) mod a11y_bridge;
#[cfg(target_os = "android")]
pub(crate) mod android;
#[cfg(target_os = "android")]
pub(crate) mod android_a11y;
#[cfg(target_os = "android")]
mod android_bridges;
#[cfg(target_os = "android")]
pub use android_bridges::install_process_bridges;
#[cfg(target_os = "android")]
pub(crate) mod android_ime;
#[cfg(target_os = "android")]
pub(crate) mod android_phone;
#[cfg(target_os = "android")]
pub(crate) mod android_window;
pub mod desktop_facts;
#[cfg(any(target_os = "android", test))]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) mod desktop_mode;
pub mod device;
#[cfg(not(target_arch = "wasm32"))]
pub mod drop_target;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod files;
#[cfg(any(target_os = "android", test))]
pub(crate) mod ime_bridge;
pub(crate) mod inserted;
pub(crate) mod keyboard;
#[cfg(any(target_os = "android", test))]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) mod pointer;
pub(crate) mod private_file;
pub mod stored;
pub mod system;
pub mod system_config;
pub(crate) mod typing;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod web_a11y;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) mod web_back;
#[cfg(any(target_arch = "wasm32", test))]
// Its callers are the web app; natively only the tests are.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub mod web_bridge;

pub use system::CalendarEvent;

pub mod budget;
pub mod outward;
#[cfg(any(target_os = "android", test))]
pub mod resume;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};

use egui::Context;
use zalor_model::{ConvId, State};

pub use crate::attach::pick::PickKind;

/// The longest text taken from another app's share, in characters; the rest is dropped.
pub const MAX_SHARED_TEXT: usize = 10_000;
/// The largest picture taken from the keyboard, in bytes.
pub const MAX_PASTED_IMAGE_BYTES: usize = 25 * 1024 * 1024;
/// The largest side of a pasted picture, in pixels.
const MAX_PASTED_SIDE: u32 = 8192;

/// Where [`Platform::export`] puts a copy of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportTo {
    /// Where the user says ("Save as...").
    Chosen,
    /// The phone's gallery (pictures and videos; anything else goes to Downloads).
    Gallery,
    /// The phone's Downloads folder.
    Downloads,
}

/// The system's side. No method waits for the user; none may log a path, a URI or a content.
pub trait Platform: Send + Sync {
    /// Lets the user choose files. `done` gets private copies of them, or nothing when
    /// cancelled.
    fn pick(&self, kind: PickKind, done: Sender<Vec<PathBuf>>);
    /// Saves a copy of `file` outside the app, under the file's own name.
    fn export(&self, file: &Path, to: ExportTo);
    /// Opens `file` in another app.
    fn open_file(&self, file: &Path);
    /// Offers `file` to other apps.
    fn share_file(&self, file: &Path);
    /// Opens a web, mail or phone link.
    fn open_url(&self, url: &str);
    fn copy_text(&self, text: &str);
    fn copy_image(&self, png: &[u8]);
    /// The text on the clipboard, for a hardware keyboard's paste.
    fn clipboard_text(&self) -> Option<String> {
        None
    }
    /// Starts dragging `what` to another app, while the mouse button is still down.
    fn drag_out(&self, _what: outward::Dragged) {}
    /// Offers `text` and `files` to other apps in one go.
    fn share(&self, _text: Option<&str>, _files: &[PathBuf]) {}
    /// Opens the calendar app with `event` filled in.
    fn add_to_calendar(&self, _event: &CalendarEvent) {}
    /// Reads `text` aloud with the system voice; `None` stops it.
    fn speak(&self, _text: Option<&str>) {}
    /// Whether there is a system voice, and whether it is speaking.
    fn speech(&self) -> crate::Speech {
        crate::Speech::Unavailable
    }
    /// Whether [`Platform::drag_out`] does anything.
    fn drags_out(&self) -> bool {
        false
    }
    /// The system's actions on text that some installed app answers.
    fn text_actions(&self) -> Vec<outward::TextAction> {
        Vec::new()
    }
    /// Hands `text` to the app for `action`.
    fn text_action(&self, _action: outward::TextAction, _text: &str) {}
    /// Deletes the copies that were handed to other apps: the account they are from left.
    fn forget_handed_out(&self) {}
    /// Deletes the private copies among `files` that will not be sent after all.
    fn discard(&self, files: &[PathBuf]);
    /// Keeps other apps' windows off the main window while a question must be read as it is
    /// drawn. False where nothing was done.
    fn hide_overlays(&self, _on: bool) -> bool {
        false
    }
}

static PLATFORM: OnceLock<Arc<dyn Platform>> = OnceLock::new();

/// Call once, before the UI starts.
pub fn set_platform(platform: Arc<dyn Platform>) {
    let _ = PLATFORM.set(platform);
}

pub(crate) fn get() -> Option<Arc<dyn Platform>> {
    PLATFORM.get().cloned()
}

/// What another app shared with this one.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Share {
    /// Private copies of the shared files.
    pub files: Vec<PathBuf>,
    pub text: Option<String>,
    /// The chat the user picked in the system's share sheet (a direct share target).
    pub target: Option<ConvId>,
    /// The app the system says the share comes from, when it says.
    pub from: Option<String>,
}

zalo_redact::redacted_debug!(
    struct Share {}
);

/// What the user is told about something the system did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    Saved,
    SaveFailed,
    /// Something shared or picked could not be taken (too large, unreadable, refused).
    Refused,
    /// No app can open the file or link.
    NoApp,
    /// The files shared or picked are too large together.
    TooLarge,
    /// Picked files were dropped: their chat closed, locked or was left before they were sent.
    NotAttached,
    /// A save, open or share was dropped because its chat view closed first.
    NotDone,
    /// Files that waited for their chat too long, or were too large to keep, were removed.
    NotKept,
    /// A picture was copied.
    Copied,
}

impl Notice {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn text(self) -> &'static str {
        crate::i18n::t(match self {
            Self::Saved => "platform.saved",
            Self::SaveFailed => "platform.save_failed",
            Self::Refused => "platform.refused",
            Self::NoApp => "platform.no_app",
            Self::TooLarge => "platform.too_large",
            Self::NotAttached => "platform.not_attached",
            Self::NotDone => "platform.not_done",
            Self::NotKept => "platform.not_kept",
            Self::Copied => "files.image_copied",
        })
    }
}

/// What the system hands to the app.
pub enum Incoming {
    Share(Share),
    /// An encoded picture the keyboard inserted.
    PastedImage(Vec<u8>),
    /// Private copies of what the keyboard or the clipboard put in, for the chat in view.
    Inserted(Vec<PathBuf>),
    Notice(Notice),
}

/// How long a share waits for someone to sign in, in milliseconds. After that it is dropped: it
/// was not meant for whoever signs in later.
pub(crate) const SIGNED_OUT_SHARE_MS: i64 = 5 * 60 * 1000;

/// Whether what has waited since `since` for a sign-in has waited too long. A clock set back
/// must not keep it for longer.
pub(crate) fn share_too_old(since: i64, now: i64) -> bool {
    !(0..SIGNED_OUT_SHARE_MS).contains(&(now - since))
}

/// A share not looked at yet.
struct Waiting {
    share: Share,
    /// When it arrived, in milliseconds (wall clock: it must count the time a phone sleeps).
    at: i64,
    /// It was seen waiting with nobody signed in, so it expires.
    signed_out: bool,
}

impl Waiting {
    fn expired(&self, now: i64) -> bool {
        self.signed_out && share_too_old(self.at, now)
    }
}

#[derive(Default)]
struct Shares(Vec<Waiting>);

impl Shares {
    fn push(&mut self, share: Share, now: i64) {
        self.0.push(Waiting {
            share,
            at: now,
            signed_out: false,
        });
    }

    /// Drops the expired ones and returns their files.
    fn expire(&mut self, now: i64) -> Vec<PathBuf> {
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.0)
            .into_iter()
            .partition(|w| w.expired(now));
        self.0 = kept;
        gone.into_iter().flat_map(|w| w.share.files).collect()
    }

    /// To call while nobody is signed in: the expired files, and how long until the next one
    /// expires.
    fn wait_signed_out(&mut self, now: i64) -> (Vec<PathBuf>, Option<i64>) {
        self.0.iter_mut().for_each(|w| w.signed_out = true);
        let gone = self.expire(now);
        let next = self
            .0
            .iter()
            .map(|w| w.at + SIGNED_OUT_SHARE_MS - now)
            .min();
        (gone, next)
    }

    /// The shares still wanted, and the files of those that are not.
    fn take(&mut self, now: i64) -> (Vec<Share>, Vec<PathBuf>) {
        let gone = self.expire(now);
        let shares = std::mem::take(&mut self.0);
        (shares.into_iter().map(|w| w.share).collect(), gone)
    }

    /// Forgets everything and returns the files.
    fn clear(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.0)
            .into_iter()
            .flat_map(|w| w.share.files)
            .collect()
    }
}

#[derive(Default)]
struct Inbox {
    shares: Shares,
    images: Vec<Arc<egui::ColorImage>>,
    /// What [`Incoming::Inserted`] brought, with when it did.
    inserted: Vec<(Vec<PathBuf>, i64)>,
}

static INBOX: Mutex<Inbox> = Mutex::new(Inbox {
    shares: Shares(Vec::new()),
    images: Vec::new(),
    inserted: Vec::new(),
});

fn inbox() -> std::sync::MutexGuard<'static, Inbox> {
    INBOX.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Copies handed to uploads, to be deleted once their chats have nothing left uploading (a
/// failed attachment cannot be retried, so nothing reads them after that).
#[derive(Default)]
pub(crate) struct SentCopies(Vec<(ConvId, Vec<PathBuf>)>);

impl SentCopies {
    /// Call with the uploads already started.
    pub(crate) fn add(&mut self, conv: &ConvId, files: &[PathBuf]) {
        self.0.push((conv.clone(), files.to_vec()));
    }

    /// The files no chat is uploading any more.
    pub(crate) fn take_done(&mut self, state: &State) -> Vec<PathBuf> {
        let (busy, done): (Vec<_>, Vec<_>) = std::mem::take(&mut self.0)
            .into_iter()
            .partition(|(conv, _)| state.uploads(conv).next().is_some());
        self.0 = busy;
        let mut files: Vec<PathBuf> = done.into_iter().flat_map(|(_, files)| files).collect();
        files.sort();
        files.dedup();
        // The same file may still be on its way to another chat.
        files.retain(|file| !self.0.iter().any(|(_, busy)| busy.contains(file)));
        files
    }
}

static WAKER: RwLock<Option<Context>> = RwLock::new(None);

fn waker() -> Option<Context> {
    WAKER.read().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Set while Android destroys the activity of a process that goes on: the window closes, the
/// client behind it stays.
static DETACHING: AtomicBool = AtomicBool::new(false);

/// The UI's exit that follows is only the window's.
pub fn set_detaching(on: bool) {
    DETACHING.store(on, Ordering::SeqCst);
}

/// Whether the window is closing under a process that goes on.
pub fn detaching() -> bool {
    DETACHING.load(Ordering::SeqCst)
}

/// Call once, so that what arrives from other threads is drawn without waiting for input.
#[cfg(target_os = "android")]
pub(crate) fn set_waker(ctx: Context) {
    *WAKER.write().unwrap_or_else(PoisonError::into_inner) = Some(ctx);
}

/// Asks for a frame: something arrived. Callable from any thread.
pub fn wake() {
    crate::diagnostics::vitals::woken();
    if let Some(ctx) = waker() {
        ctx.request_repaint();
    }
    // A file picked for a bubble arrives this way.
    crate::host::poke();
}

/// Gives back the pictures not on screen.
#[cfg(target_os = "android")]
pub(crate) fn trim_memory() {
    if let Some(ctx) = waker() {
        crate::media::trim(&ctx);
    }
    crate::host::trim();
}

/// Takes `incoming` for the next frame. Callable from any thread; a picture is decoded here, so
/// not from the UI's.
pub fn deliver(incoming: Incoming) {
    match incoming {
        // The device check's own file, back through the share sheet: for no chat.
        Incoming::Share(share)
            if crate::diagnostics::device_check::take_shared(
                &share.files,
                share.text.as_deref(),
            ) => {}
        Incoming::Share(share) => {
            let now = crate::time_fmt::now().millis();
            inbox().shares.push(share, now);
        }
        Incoming::PastedImage(bytes) => match decode_pasted(&bytes) {
            Some(image) => inbox().images.push(Arc::new(image)),
            None => with_notices(|n| n.push(None, Notice::Refused)),
        },
        Incoming::Inserted(files) => deliver_inserted(files),
        Incoming::Notice(notice) => with_notices(|n| n.push(None, notice)),
    }
    wake();
}

/// One still picture becomes a paste; the rest waits for the chat in view.
fn deliver_inserted(files: Vec<PathBuf>) {
    if let [file] = files.as_slice()
        && inserted::kind(file) == inserted::Kind::Still
        && let Some(image) = std::fs::read(file).ok().and_then(|b| decode_pasted(&b))
    {
        inbox().images.push(Arc::new(image));
        if let Some(platform) = get() {
            platform.discard(&files);
        }
        return;
    }
    let files = inserted::prepare(files);
    let now = crate::time_fmt::now().millis();
    inbox().inserted.push((files, now));
}

/// What was inserted and not yet taken: first what is still wanted, then what waited too long.
pub(crate) fn take_inserted(now: i64) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let all = std::mem::take(&mut inbox().inserted);
    split_fresh(all, now)
}

fn split_fresh(all: Vec<(Vec<PathBuf>, i64)>, now: i64) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let (fresh, stale): (Vec<_>, Vec<_>) = all
        .into_iter()
        .partition(|(_, at)| (0..inserted::INSERTED_WAIT_MS).contains(&(now - at)));
    let files = |of: Vec<(Vec<PathBuf>, i64)>| of.into_iter().flat_map(|(f, _)| f).collect();
    (files(fresh), files(stale))
}

/// The shares not looked at yet (they wait here until an account is signed in), and the files of
/// those that waited too long ([`SIGNED_OUT_SHARE_MS`]).
pub(crate) fn take_shares(now: i64) -> (Vec<Share>, Vec<PathBuf>) {
    inbox().shares.take(now)
}

/// [`Shares::wait_signed_out`] on what arrived.
pub(crate) fn shares_wait_signed_out(now: i64) -> (Vec<PathBuf>, Option<i64>) {
    inbox().shares.wait_signed_out(now)
}

/// The account left: forgets what was shared to it and returns the files.
pub(crate) fn drop_shares() -> Vec<PathBuf> {
    let mut files = inbox().shares.clear();
    files.extend(
        std::mem::take(&mut inbox().inserted)
            .into_iter()
            .flat_map(|(f, _)| f),
    );
    files
}

/// The most notices kept.
const NOTICES: usize = 16;

struct Told {
    /// The chat whose own window (a head or bubble) caused it; `None` for the main window's.
    chat: Option<ConvId>,
    notice: Notice,
    /// The main window has shown it.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(dead_code, reason = "the web has no banners")
    )]
    in_main: bool,
}

/// The notices not dealt with. The main window shows every one once; a chat's own window shows
/// those it caused until they are dismissed there, whatever the main window did with them.
#[derive(Default)]
struct Notices(Vec<Told>);

impl Notices {
    fn push(&mut self, chat: Option<ConvId>, notice: Notice) {
        self.0.retain(|t| t.chat != chat || t.notice != notice);
        self.0.push(Told {
            chat,
            notice,
            in_main: false,
        });
        let over = self.0.len().saturating_sub(NOTICES);
        self.0.drain(..over);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn take_for_main(&mut self) -> Vec<Notice> {
        let new = self.0.iter_mut().filter(|t| !t.in_main);
        let taken = new
            .map(|t| {
                t.in_main = true;
                t.notice
            })
            .collect();
        self.0.retain(|t| t.chat.is_some());
        taken
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn of(&self, chat: &ConvId) -> Vec<Notice> {
        let own = self.0.iter().filter(|t| t.chat.as_ref() == Some(chat));
        own.map(|t| t.notice).collect()
    }

    /// Dismissed in `chat`'s own window: the main window still shows what it has not.
    #[cfg(not(target_arch = "wasm32"))]
    fn dismiss(&mut self, chat: &ConvId) {
        self.0
            .retain(|t| t.chat.as_ref() != Some(chat) || !t.in_main);
        for told in &mut self.0 {
            if told.chat.as_ref() == Some(chat) {
                told.chat = None;
            }
        }
    }

    /// Conversation ids repeat across accounts.
    fn forget_chats(&mut self) {
        self.0.retain(|t| t.chat.is_none());
    }
}

/// The process's. Tests run side by side: each thread has its own.
fn with_notices<R>(f: impl FnOnce(&mut Notices) -> R) -> R {
    #[cfg(not(test))]
    {
        static NOTICES_KEPT: std::sync::Mutex<Notices> = std::sync::Mutex::new(Notices(Vec::new()));
        f(&mut NOTICES_KEPT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))
    }
    #[cfg(test)]
    {
        thread_local! {
            static NOTICES_KEPT: std::cell::RefCell<Notices> =
                const { std::cell::RefCell::new(Notices(Vec::new())) };
        }
        NOTICES_KEPT.with_borrow_mut(f)
    }
}

/// [`Incoming::Notice`] with where it was caused. Callable from any thread.
pub fn deliver_notice(chat: Option<ConvId>, notice: Notice) {
    with_notices(|n| n.push(chat, notice));
    wake();
}

/// What the main window has not shown yet.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn take_notices() -> Vec<Notice> {
    with_notices(Notices::take_for_main)
}

/// What `chat`'s own window shows.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn notices_of(chat: &ConvId) -> Vec<Notice> {
    with_notices(|n| n.of(chat))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn dismiss_notices(chat: &ConvId) {
    with_notices(|n| n.dismiss(chat));
}

pub(crate) fn forget_chat_notices() {
    with_notices(Notices::forget_chats);
}

/// The pictures pasted since the last frame, as egui's paste events.
#[cfg(target_os = "android")]
pub(crate) fn take_paste_events() -> Vec<egui::Event> {
    std::mem::take(&mut inbox().images)
        .into_iter()
        .map(egui::Event::PasteImage)
        .collect()
}

/// A pasted picture, refusing one too large to hold.
fn decode_pasted(bytes: &[u8]) -> Option<egui::ColorImage> {
    if bytes.len() > MAX_PASTED_IMAGE_BYTES {
        return None;
    }
    let decoder = crate::picture::decoder(bytes).ok()?;
    let (width, height) = image::ImageDecoder::dimensions(&decoder);
    if width > MAX_PASTED_SIDE || height > MAX_PASTED_SIDE {
        return None;
    }
    let rgba = image::DynamicImage::from_decoder(decoder).ok()?.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(
        size,
        rgba.as_raw(),
    ))
}

/// Hands the copy and open-link requests of the app to the platform. A plugin's output hook, so
/// that it sees what egui itself asks at the end of a pass (the copy of selected label text), after
/// the screens have taken the links they handle themselves.
#[cfg(any(target_os = "android", test))]
pub(crate) struct RouteOutput(pub(crate) Arc<dyn Platform>);

#[cfg(any(target_os = "android", test))]
impl egui::Plugin for RouteOutput {
    fn debug_name(&self) -> &'static str {
        "zalor-platform-output"
    }

    fn output_hook(&mut self, _ctx: &egui::Context, output: &mut egui::FullOutput) {
        route_output(&mut output.platform_output, self.0.as_ref());
    }
}

#[cfg(any(target_os = "android", test))]
fn route_output(output: &mut egui::PlatformOutput, platform: &dyn Platform) {
    output.commands.retain(|command| {
        match command {
            egui::OutputCommand::CopyText(text) => platform.copy_text(text),
            egui::OutputCommand::CopyImage(image) => {
                match crate::attach::pick::color_image_png(image) {
                    Ok((png, _)) => platform.copy_image(&png),
                    Err(e) => log::warn!("cannot copy a picture: {e}"),
                }
            }
            egui::OutputCommand::OpenUrl(open) => {
                if crate::card_actions::may_open(&open.url) {
                    platform.open_url(&open.url);
                }
            }
            egui::OutputCommand::TextSelectionSettled(_) => return true,
        }
        false
    });
}

/// Whether a URI another app sent may be read: a `content:` URI of another app's provider.
/// `own` is this app's package; its providers are `own` or start with `own.`.
#[must_use]
pub fn allowed_content_uri(uri: &str, own: &str) -> bool {
    let Some((scheme, rest)) = uri.split_once("://") else {
        return false;
    };
    if scheme != "content" {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    // `0@authority` names a user's copy of the same provider; a percent escape could hide one.
    let host = authority.rsplit('@').next().unwrap_or_default();
    if host.is_empty() || host.contains('%') {
        return false;
    }
    let host = host.to_ascii_lowercase();
    let own = own.to_ascii_lowercase();
    host != own && !host.starts_with(&format!("{own}."))
}

/// A file name made from another app's `display` name: its last path component, without
/// separators or control characters, short enough for the file system. `extension` (from the
/// MIME type, may be empty) is added to a name that has none.
#[must_use]
pub fn safe_file_name(display: &str, extension: &str) -> String {
    let base = display
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or_default();
    let (stem, own) = match base.rsplit_once('.') {
        Some((stem, ext))
            if !stem.is_empty()
                && !ext.is_empty()
                && ext.len() <= 16
                && ext.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            (stem, ext.to_owned())
        }
        _ => (base, String::new()),
    };
    let extension = if own.is_empty() {
        extension
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(16)
            .collect()
    } else {
        own
    };
    // Control characters stay: `disk_name` marks where they were.
    let stem = stem.trim_matches(|c: char| c == '.' || (c.is_whitespace() && !c.is_control()));
    let stem = if stem.is_empty() { "download" } else { stem };
    // `disk_name` shortens a long name between characters as a reader sees them, keeping the
    // extension, so it is given the whole name.
    if extension.is_empty() {
        zalor_model::storage::disk_name(stem)
    } else {
        zalor_model::storage::disk_name(&format!("{stem}.{extension}"))
    }
}

/// Shared text, trimmed and capped; `None` when nothing is left.
#[must_use]
pub fn shared_text(text: &str) -> Option<String> {
    let text: String = text.trim().chars().take(MAX_SHARED_TEXT).collect();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod inserted_wait_tests {
    use super::*;

    #[test]
    fn what_was_inserted_waits_a_moment_for_its_chat_only() {
        let all = vec![
            (vec![PathBuf::from("old")], 1_000),
            (vec![PathBuf::from("new")], 20_000),
            // The clock was set back.
            (vec![PathBuf::from("ahead")], 90_000),
        ];
        let (fresh, stale) = split_fresh(all, 21_000);
        assert_eq!(fresh, [PathBuf::from("new")]);
        assert_eq!(stale, [PathBuf::from("old"), PathBuf::from("ahead")]);
    }
}

#[cfg(test)]
pub(crate) mod tests;
