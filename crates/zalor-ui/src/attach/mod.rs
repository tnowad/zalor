//! Attachments in the open conversation (`docs/re/attachments.md`): send photos (dialog, drag and
//! drop, paste), files, a contact's name card, a screenshot and a saved bank account, plus the
//! upload progress chips.
//!
//! [`AttachUi::request`] starts one of the five actions; the composer toolbar maps its
//! `ComposerAction`s onto [`AttachRequest`] (`PickPhotos`, `AttachFile`, `ShareContact`,
//! `Screenshot`, `BankAccount`). [`AttachUi::show`] runs every pass while a conversation is open:
//! it handles dropped files, pasted images and the screenshot shortcuts, polls the background
//! work (file dialogs, screen capture) and draws the dialogs. The composer toolbar drives
//! [`AttachUi::request`] and draws the upload [`chips`]; with [`AttachUi::show_toolbar`] set
//! (tests, or without the composer) a small toolbar and the chip strip are drawn here instead.

pub mod annotate;
pub mod capture;
pub(crate) mod dialogs;
#[cfg(not(target_arch = "wasm32"))]
mod explorer;
mod reach;
pub(crate) use reach::input_reaches_chat;
mod edit_ops;
mod editing;
pub mod editor;
mod history;
#[cfg(test)]
mod layout_tests;
mod parked;
pub mod pick;
pub mod scan;
pub mod store;
#[cfg(not(target_arch = "wasm32"))]
mod video_edit;
#[cfg(not(target_arch = "wasm32"))]
pub use video_edit::set_temp_dir;
mod videos;
use videos::{needs_a_look, needs_a_video_look};

use crate::components::button::Button;
use crate::components::icon_button::IconButton;
use crate::i18n::{t, tf};
use crate::my_docs_picker::{MyDocsPicker, PickOutcome};
use crate::platform::SentCopies;
use crate::tokens::{pad, radius, text};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use egui::{Context, Ui};
#[cfg(not(target_arch = "wasm32"))]
use egui::{ViewportCommand, ViewportId};
use zalor_model::{Command, ConvId, State};

use crate::model::ModelCore;
use crate::platform::Notice;
use crate::{icons, theme, time_fmt, widgets};
use capture::ScreenCapture;
use dialogs::{BankDialog, BankOutcome, ContactOutcome, ContactPicker, CropDialog, CropOutcome};
pub(crate) use editing::take_edited;
pub(crate) use parked::drop_all as drop_parked;
pub(crate) use parked::sweep as sweep_parked;
use pick::{MAX_PER_SEND, PickKind};
use store::{Prefs, PrefsStore};

/// The attachment actions of the composer toolbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttachRequest {
    PickPhotos,
    AttachFile,
    ShareContact,
    /// Capture the screen, using the saved "hide zalor" choice.
    Screenshot,
    /// Capture the screen with the zalor window minimised this time (Zalo PC's second hotkey).
    ScreenshotHidden,
    /// Capture after this many seconds, to open a menu or a window first.
    ScreenshotDelayed(u8),
    BankAccount,
    /// Pick a folder and send it zipped.
    SendFolder,
    /// "Send from My Documents".
    MyDocuments,
    /// Pick photos and edit them before sending.
    EditPhotos,
    /// Draw on a blank canvas and send it as a photo.
    Doodle,
    /// Scan a sheet of paper from a photo or the camera.
    Scan,
}

/// How long the window gets to disappear before the capture (Zalo PC waits 200 ms).
#[cfg(not(target_arch = "wasm32"))]
const HIDE_DELAY: Duration = Duration::from_millis(400);

type CaptureResult = Result<image::RgbaImage, String>;

enum Shot {
    Idle,
    Capturing(Receiver<CaptureResult>),
    Cropping(Box<CropDialog>),
}

/// Attachment state for the open conversation.
pub struct AttachUi {
    store: PrefsStore,
    /// The switches of the device and the bank accounts of `account`.
    prefs: Prefs,
    /// Whose saved bank accounts `prefs` holds.
    account: Option<String>,
    /// The saved bank accounts of an earlier version that wait for their owner.
    unowned: Vec<store::SavedAccount>,
    capture: Arc<dyn ScreenCapture>,
    /// The wait before the next capture.
    delay: Duration,
    dialogs: Vec<(ConvId, PickKind, Receiver<Vec<PathBuf>>)>,
    shot: (Option<ConvId>, Shot),
    contacts: Option<(ConvId, ContactPicker)>,
    docs: Option<(ConvId, MyDocsPicker)>,
    bank: Option<(ConvId, BankDialog)>,
    editing: Option<editing::Editing>,
    /// Files pasted or dropped, waiting for the go-ahead.
    asked: Option<Asked>,
    /// Answers of file dialogs that came while a question was up.
    later: std::collections::VecDeque<Asked>,
    /// The keys of a paste whose press has not been seen: see [`explorer::pasted`].
    #[cfg(not(target_arch = "wasm32"))]
    paste_keys: explorer::PasteKeys,
    /// Reads the files copied in Explorer; replaced in tests.
    #[cfg(not(target_arch = "wasm32"))]
    files_copied: fn() -> Vec<PathBuf>,
    #[cfg(not(target_arch = "wasm32"))]
    video_edit: Option<video_edit::VideoEdit>,
    /// Trimmed copies of videos on their way out, removed once nothing is uploading them.
    #[cfg(not(target_arch = "wasm32"))]
    trimmed: crate::platform::SentCopies,
    scanning: Option<(ConvId, scan::ScanDialog)>,
    notice: Option<String>,
    /// The chat drawn last: its notice goes when another is.
    shown_for: Option<ConvId>,
    /// Videos being looked into before they are sent.
    #[cfg(not(target_arch = "wasm32"))]
    probing: Vec<videos::Probe>,
    /// Files whose details cannot be removed, waiting to hear whether to send them.
    #[cfg(not(target_arch = "wasm32"))]
    asking: Vec<videos::Asking>,
    /// The picked and shared files being uploaded.
    pub(crate) sent: SentCopies,
    /// Draw the built-in attach buttons (off once the composer toolbar drives [`Self::request`]).
    pub show_toolbar: bool,
}

/// Files named in the question before sending; the rest are counted.
const PASTE_LISTED: usize = 5;

/// Files that are not sent until the user says so.
struct Asked {
    /// Whose chat it is: the question does not outlive the account.
    account: Option<zalor_model::UserId>,
    conv: ConvId,
    files: Vec<PathBuf>,
    how: How,
}

/// Where the files of a question came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum How {
    Pasted,
    Dropped,
    /// The system's file dialog, as photos and videos (or a folder).
    Picked,
    /// The system's file dialog, as files.
    PickedFiles,
    /// Private copies of what the keyboard or the clipboard put in.
    Inserted,
    /// Of those, what goes unchanged, as a file.
    InsertedFiles,
}

impl How {
    /// Whether the files are copies of our own, to be deleted when they are done with.
    fn private_copies(self) -> bool {
        !matches!(self, Self::Pasted | Self::Dropped)
    }
}

impl Default for AttachUi {
    fn default() -> Self {
        Self::new(PrefsStore::locate(), capture::default_capture())
    }
}

impl AttachUi {
    pub fn new(store: PrefsStore, capture: Box<dyn ScreenCapture>) -> Self {
        let prefs = store.load(None);
        Self {
            unowned: store.unowned(),
            store,
            prefs,
            account: None,
            capture: Arc::from(capture),
            delay: Duration::ZERO,
            dialogs: Vec::new(),
            shot: (None, Shot::Idle),
            contacts: None,
            docs: None,
            bank: None,
            editing: None,
            asked: None,
            later: std::collections::VecDeque::new(),
            #[cfg(not(target_arch = "wasm32"))]
            paste_keys: explorer::PasteKeys::default(),
            #[cfg(not(target_arch = "wasm32"))]
            files_copied: explorer::files_copied,
            #[cfg(not(target_arch = "wasm32"))]
            video_edit: None,
            #[cfg(not(target_arch = "wasm32"))]
            trimmed: crate::platform::SentCopies::default(),
            scanning: None,
            notice: None,
            shown_for: None,
            #[cfg(not(target_arch = "wasm32"))]
            probing: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            asking: Vec::new(),
            sent: SentCopies::default(),
            show_toolbar: true,
        }
    }

    /// The buttons and dialogs of a conversation's own window: the same saved choices, its own
    /// picks and dialogs.
    pub(crate) fn for_window(&self) -> Self {
        Self {
            store: self.store.clone(),
            prefs: self.prefs.clone(),
            account: self.account.clone(),
            unowned: self.unowned.clone(),
            capture: self.capture.clone(),
            delay: Duration::ZERO,
            dialogs: Vec::new(),
            shot: (None, Shot::Idle),
            contacts: None,
            docs: None,
            bank: None,
            editing: None,
            asked: None,
            later: std::collections::VecDeque::new(),
            #[cfg(not(target_arch = "wasm32"))]
            paste_keys: explorer::PasteKeys::default(),
            #[cfg(not(target_arch = "wasm32"))]
            files_copied: explorer::files_copied,
            #[cfg(not(target_arch = "wasm32"))]
            video_edit: None,
            #[cfg(not(target_arch = "wasm32"))]
            trimmed: crate::platform::SentCopies::default(),
            scanning: None,
            notice: None,
            shown_for: None,
            #[cfg(not(target_arch = "wasm32"))]
            probing: Vec::new(),
            #[cfg(not(target_arch = "wasm32"))]
            asking: Vec::new(),
            sent: SentCopies::default(),
            show_toolbar: false,
        }
    }

    /// Whether the question before sending files is up.
    #[cfg(test)]
    pub(crate) fn asking_to_send(&self) -> bool {
        self.asked.is_some()
    }

    /// Shows `notice` over the chat.
    pub(crate) fn say(&mut self, notice: String) {
        self.notice = Some(notice);
    }

    /// Takes over the account and the saved choices of `other`, the other window's.
    pub(crate) fn adopt(&mut self, other: &Self) {
        if self.account != other.account {
            self.account.clone_from(&other.account);
            self.bank = None;
        }
        self.prefs.clone_from(&other.prefs);
        self.unowned.clone_from(&other.unowned);
    }

    /// Drops every dialog, picker and capture still open for a chat: the next account may have
    /// a chat of the same id, and must not be sent what was picked for the one before.
    pub(crate) fn forget(&mut self) {
        self.refuse_picks();
        parked::drop_all();
        // The chats' notices are the account's.
        crate::platform::forget_chat_notices();
        self.shot = (None, Shot::Idle);
        self.contacts = None;
        self.docs = None;
        self.bank = None;
        self.editing = None;
        self.notice = None;
    }

    /// Everything picked and not yet sent, taken out of this view.
    fn take_picks(&mut self) -> Vec<parked::Held> {
        let pickers = std::mem::take(&mut self.dialogs)
            .into_iter()
            .map(|(conv, kind, rx)| parked::Held::Picker(conv, kind, rx, None));
        let questions = self.asked.take().into_iter().chain(self.later.drain(..));
        #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
        let mut held: Vec<_> = pickers
            .chain(questions.map(parked::Held::Question))
            .collect();
        #[cfg(not(target_arch = "wasm32"))]
        self.take_prepared(&mut held);
        held
    }

    /// The files past the question: a send still being prepared cannot wait, as it would go out
    /// by surprise later; the question about their details can.
    #[cfg(not(target_arch = "wasm32"))]
    fn take_prepared(&mut self, held: &mut Vec<parked::Held>) {
        held.extend(self.asking.drain(..).map(parked::Held::Details));
        held.extend(self.probing.drain(..).map(videos::Probe::lost));
        // An editor cannot wait: the copies it holds are deleted with it.
        let open = [
            self.video_edit
                .take()
                .map(|edit| (edit.conv().clone(), edit.files())),
            self.editing
                .take()
                .map(|editing| (editing.conv().clone(), editing.files())),
            self.scanning.take().map(|(conv, _)| (conv, Vec::new())),
        ];
        held.extend(
            open.into_iter()
                .flatten()
                .map(|(conv, files)| parked::Held::Lost(conv, files)),
        );
    }

    /// Drops what was picked and not sent, and says so.
    pub(crate) fn refuse_picks(&mut self) {
        let held = self.take_picks();
        parked::refuse(held, Notice::NotAttached, false);
    }

    /// The view is going away while `account` may still have it: what can wait does, for the
    /// next view of its chat.
    pub(crate) fn park_picks(&mut self) {
        let (lost, held): (Vec<_>, Vec<_>) = self
            .take_picks()
            .into_iter()
            .partition(|held| matches!(held, parked::Held::Lost(..)));
        parked::refuse(lost, Notice::NotAttached, true);
        match &self.account {
            Some(account) => parked::park(&zalor_model::UserId::new(account.as_str()), held),
            None => parked::refuse(held, Notice::NotAttached, false),
        }
    }

    /// Takes back what waited for `conv`.
    fn claim_picks(&mut self, state: &State, conv: &ConvId) {
        for held in parked::claim(state, conv) {
            match held {
                parked::Held::Picker(conv, kind, rx, answer) => {
                    // An answer already taken from the picker is given again.
                    let rx = answer.map_or(rx, |paths| {
                        let (tx, rx) = mpsc::channel();
                        let _ = tx.send(paths);
                        rx
                    });
                    self.dialogs.push((conv, kind, rx));
                }
                parked::Held::Question(asked) => self.later.push_back(asked),
                #[cfg(not(target_arch = "wasm32"))]
                parked::Held::Details(asking) => self.asking.push(asking),
                parked::Held::Lost(..) => {}
            }
        }
    }

    /// Takes the saved bank accounts of the account that is signed in now.
    pub fn set_account(&mut self, account: Option<&str>) {
        if self.account.as_deref() == account {
            return;
        }
        self.account = account.map(str::to_owned);
        self.prefs = self.store.load(account);
        self.unowned = self.store.unowned();
        // An open dialog is about the account that left.
        self.bank = None;
        // Files picked or a screenshot taken after this are not sent by the next account, which
        // may have a chat of the same id.
        self.refuse_picks();
        self.editing = None;
        self.scanning = None;
        self.shot = (None, Shot::Idle);
        self.contacts = None;
        self.docs = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.video_edit = None;
            self.probing.clear();
            self.asking.clear();
        }
    }

    /// Starts `request` for `conv`. Returns commands to dispatch (the bank list).
    pub fn request(
        &mut self,
        ctx: &Context,
        state: &State,
        conv: &ConvId,
        request: AttachRequest,
    ) -> Option<Command> {
        match request {
            AttachRequest::PickPhotos => self.open_dialog(conv, PickKind::Photos),
            AttachRequest::AttachFile => self.open_dialog(conv, PickKind::Files),
            AttachRequest::SendFolder => self.open_dialog(conv, PickKind::Folder),
            AttachRequest::MyDocuments => {
                self.docs = Some((conv.clone(), MyDocsPicker::default()));
            }
            AttachRequest::EditPhotos => self.open_dialog(conv, PickKind::EditPhotos),
            AttachRequest::Doodle => self.doodle(conv),
            AttachRequest::Scan => {
                self.scanning = Some((conv.clone(), scan::ScanDialog::default()));
            }
            AttachRequest::ShareContact => {
                self.contacts = Some((conv.clone(), ContactPicker::default()));
            }
            AttachRequest::Screenshot => {
                let hide = self.prefs.hide_window_on_capture;
                self.start_capture(ctx, conv, hide);
            }
            AttachRequest::ScreenshotHidden => self.start_capture(ctx, conv, true),
            AttachRequest::ScreenshotDelayed(secs) => {
                let hide = self.prefs.hide_window_on_capture;
                self.delay = Duration::from_secs(u64::from(secs));
                self.start_capture(ctx, conv, hide);
            }
            AttachRequest::BankAccount => {
                self.bank = Some((conv.clone(), BankDialog::default()));
                return state.load_banks();
            }
        }
        None
    }

    /// Whether photos go out in HD.
    pub fn hd_photos(&self) -> bool {
        self.prefs.hd_photos
    }

    /// Flips the remembered HD / Standard choice (the composer's HD button).
    pub fn toggle_hd_photos(&mut self, ctx: &Context) {
        self.prefs.hd_photos = !self.prefs.hd_photos;
        publish_hd(ctx, self.prefs.hd_photos);
        self.save_prefs();
    }

    fn open_dialog(&mut self, conv: &ConvId, kind: PickKind) {
        // A phone's media picker offers videos next to the photos.
        let kind = if kind == PickKind::Photos && crate::platform::get().is_some() {
            PickKind::Media
        } else {
            kind
        };
        if self.dialogs.is_empty() {
            self.dialogs
                .push((conv.clone(), kind, pick::spawn_dialog(kind)));
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn start_capture(&mut self, ctx: &Context, conv: &ConvId, hide: bool) {
        if matches!(self.shot.1, Shot::Capturing(_)) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let capture = self.capture.clone();
        let delay = std::mem::take(&mut self.delay);
        let ctx = ctx.clone();
        let viewport = ctx.viewport_id();
        let spawned = std::thread::Builder::new()
            .name("zalor-screenshot".into())
            .spawn(move || {
                let wake = |ctx: &Context| {
                    ctx.request_repaint_of(ViewportId::ROOT);
                    ctx.request_repaint_of(viewport);
                };
                if hide {
                    ctx.send_viewport_cmd_to(viewport, ViewportCommand::Minimized(true));
                    wake(&ctx);
                    std::thread::sleep(HIDE_DELAY);
                }
                // After hiding, so the whole wait is free for arranging the screen.
                std::thread::sleep(delay);
                let result = capture.capture();
                if hide {
                    ctx.send_viewport_cmd_to(viewport, ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd_to(viewport, ViewportCommand::Focus);
                }
                let _ = tx.send(result);
                wake(&ctx);
            });
        match spawned {
            Ok(_) => self.shot = (Some(conv.clone()), Shot::Capturing(rx)),
            Err(e) => self.notice = Some(tf("attach.err_screenshot", &[("e", &e.to_string())])),
        }
    }

    /// The web has no screen capture and no worker threads, so fail with a notice immediately.
    #[cfg(target_arch = "wasm32")]
    fn start_capture(&mut self, _ctx: &Context, conv: &ConvId, _hide: bool) {
        if matches!(self.shot.1, Shot::Capturing(_)) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let _ = tx.send(self.capture.capture());
        self.shot = (Some(conv.clone()), Shot::Capturing(rx));
    }

    /// Runs every pass while `conv` is open; see the module docs.
    pub fn show(&mut self, ui: &mut Ui, core: &mut ModelCore, conv: &ConvId) {
        self.claim_picks(core.state(), conv);
        let ctx = ui.ctx().clone();
        publish_hd(&ctx, self.prefs.hd_photos);
        publish_capture(&ctx, self.capture.available());
        // As the composer's notices: another chat does not inherit this one's.
        if self.shown_for.as_ref() != Some(conv) && self.shown_for.replace(conv.clone()).is_some() {
            self.notice = None;
        }
        self.input(&ctx, core, conv);
        self.poll(&ctx, core);
        self.strip(ui, core, conv);
        self.dialogs_ui(&ctx, core);
    }

    /// Dropped and pasted files and the screenshot shortcuts. A pasted picture is the composer's:
    /// it becomes a chip there.
    fn input(&mut self, ctx: &Context, core: &mut ModelCore, conv: &ConvId) {
        // The sticker maker takes what is dropped or pasted on it.
        #[cfg(not(target_arch = "wasm32"))]
        if crate::sticker_maker::is_open(ctx) {
            return;
        }
        let modal_open = self.contacts.is_some()
            || self.bank.is_some()
            || self.editing.is_some()
            || self.asked.is_some()
            || self.scanning.is_some()
            || self.editing_video()
            || matches!(self.shot.1, Shot::Cropping(_));
        let reaches = !modal_open && input_reaches_chat(ctx);
        let in_front = !modal_open && crate::front::pane_has_input(ctx);
        #[cfg_attr(target_arch = "wasm32", expect(unused_mut))]
        let mut copied: Vec<PathBuf> = Vec::new();
        let dropped: Vec<PathBuf> = ctx.input_mut(|i| {
            // Files copied in a file manager arrive as a paste of `file://` URIs: attach them
            // instead of pasting the text. Elsewhere the text is the field's.
            #[cfg(not(target_arch = "wasm32"))]
            i.events.retain(|e| {
                let egui::Event::Paste(text) = e else {
                    return true;
                };
                if !reaches {
                    return true;
                }
                let files = crate::files::uri::paths_from_paste(text);
                copied.extend_from_slice(&files);
                files.is_empty()
            });
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        #[cfg(not(target_arch = "wasm32"))]
        if ctx.input(|i| self.paste_keys.pasted(&i.events)) && reaches && copied.is_empty() {
            copied = (self.files_copied)();
        }
        if in_front {
            self.take_inserted(core, conv);
        }
        // Zalo PC: Ctrl+Alt+S captures with Zalo, Ctrl+Alt+A without, unless changed.
        let (shot, shot_hidden) = crate::screenshot_keys::poll(ctx);
        if modal_open {
            return;
        }
        // Nothing goes on a gesture alone: a slipped drop or an unexpected clipboard is shown
        // first.
        let (files, was_dropped) = if dropped.is_empty() {
            (copied, false)
        } else {
            (dropped, true)
        };
        if (reaches || was_dropped && in_front) && !files.is_empty() {
            self.asked = Some(Asked {
                account: core.state().account().map(|a| a.user_id.clone()),
                conv: conv.clone(),
                files,
                how: if was_dropped {
                    How::Dropped
                } else {
                    How::Pasted
                },
            });
        }
        if crate::front::window_covered(ctx) || !self.capture.available() {
        } else if shot {
            let hide = self.prefs.hide_window_on_capture;
            self.start_capture(ctx, conv, hide);
        } else if shot_hidden {
            self.start_capture(ctx, conv, true);
        }
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if in_front && hovering {
            drop_overlay(ctx);
        }
    }

    /// Photos go as albums of at most nine, other files one message each. Videos, and pictures
    /// that are not re-encoded, are looked into first, off the UI thread ([`videos`]).
    pub(crate) fn send_paths(&mut self, core: &mut ModelCore, conv: &ConvId, paths: Vec<PathBuf>) {
        // Folders first, whatever their name looks like: each goes zipped, as one file.
        let (folders, paths): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| p.is_dir());
        self.send_videos_at(core, conv, folders, videos::Picked::Media);
        let (photos, files) = pick::split_paths(paths);
        let (looked, files): (Vec<_>, Vec<_>) = files.into_iter().partition(|p| needs_a_look(p));
        let now = time_fmt::now();
        for batch in photos.chunks(MAX_PER_SEND) {
            let picked = batch.iter().cloned().map(pick::photo_from_path).collect();
            let cmd = core
                .state_mut()
                .send_photos(conv, picked, self.prefs.hd_photos, now);
            core.dispatch_all(cmd);
        }
        self.send_videos_at(core, conv, looked, videos::Picked::Media);
        if !files.is_empty() {
            let items = files.into_iter().map(pick::file_from_path).collect();
            let cmd = core.state_mut().send_files(conv, items, now);
            core.dispatch_all(cmd);
        }
    }

    fn send_as_files(&mut self, core: &mut ModelCore, conv: &ConvId, paths: Vec<PathBuf>) {
        let now = time_fmt::now();
        let (videos, paths): (Vec<_>, Vec<_>) =
            paths.into_iter().partition(|p| needs_a_video_look(p));
        self.send_videos_at(core, conv, videos, videos::Picked::Files);
        for batch in paths.chunks(MAX_PER_SEND) {
            let items = batch.iter().cloned().map(pick::file_from_path).collect();
            let cmd = core.state_mut().send_files(conv, items, now);
            core.dispatch_all(cmd);
        }
    }

    /// Answers from the file dialogs and the screen capture.
    fn poll(&mut self, ctx: &Context, core: &mut ModelCore) {
        // "Edit and send" of the picture viewer.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((conv, path)) = crate::files::take_edit_request(ctx) {
            self.edit_downloaded(&conv, path);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((conv, path)) = crate::files::take_scan_request(ctx) {
            self.scanning = Some((conv, scan::ScanDialog::with_file(path)));
        }
        let mut done = Vec::new();
        for (i, (conv, kind, rx)) in self.dialogs.iter().enumerate() {
            match rx.try_recv() {
                Ok(paths) => done.push((i, Some((conv.clone(), *kind, paths)))),
                Err(TryRecvError::Disconnected) => done.push((i, None)),
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
        for (i, answer) in done.into_iter().rev() {
            self.dialogs.remove(i);
            let Some((conv, kind, paths)) = answer else {
                continue;
            };
            match kind {
                PickKind::EditPhotos => self.edit_paths(core, &conv, paths),
                PickKind::Photos | PickKind::Media | PickKind::Folder => {
                    self.ask_about(core, conv, paths, How::Picked);
                }
                PickKind::Files => self.ask_about(core, conv, paths, How::PickedFiles),
            }
        }
        if let Shot::Capturing(rx) = &self.shot.1 {
            match rx.try_recv() {
                Ok(result) => self.captured(result),
                Err(TryRecvError::Disconnected) => self.shot = (None, Shot::Idle),
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
    }

    /// What the keyboard or the clipboard brought for the chat in view.
    fn take_inserted(&mut self, core: &ModelCore, conv: &ConvId) {
        let (files, stale) = crate::platform::take_inserted(time_fmt::now().millis());
        if !stale.is_empty()
            && let Some(platform) = crate::platform::get()
        {
            platform.discard(&stale);
        }
        let (unchanged, pictures): (Vec<_>, Vec<_>) = files
            .into_iter()
            .partition(|f| crate::platform::inserted::goes_as_file(f));
        self.ask_about(core, conv.clone(), pictures, How::Inserted);
        self.ask_about(core, conv.clone(), unchanged, How::InsertedFiles);
    }

    /// Nothing chosen in a dialog leaves before Send: it waits behind the question.
    fn ask_about(&mut self, core: &ModelCore, conv: ConvId, files: Vec<PathBuf>, how: How) {
        if files.is_empty() {
            return;
        }
        self.later.push_back(Asked {
            account: core.state().account().map(|a| a.user_id.clone()),
            conv,
            files,
            how,
        });
    }

    /// The capture thread's answer: the crop dialog, or a notice and back to idle (a failed,
    /// cancelled or empty capture never reaches a texture).
    fn captured(&mut self, result: Result<image::RgbaImage, String>) {
        match result.and_then(capture::non_empty) {
            Ok(img) => {
                log::debug!("screenshot captured: {}x{}", img.width(), img.height());
                self.shot.1 = Shot::Cropping(Box::new(CropDialog::new(img)));
            }
            Err(e) => {
                log::debug!("screenshot failed: {e}");
                self.notice = Some(tf("attach.err_screenshot_failed", &[("e", e.as_str())]));
                self.shot = (None, Shot::Idle);
            }
        }
    }

    /// Upload chips, the notice and (optionally) the toolbar, below the conversation.
    fn strip(&mut self, ui: &mut Ui, core: &mut ModelCore, conv: &ConvId) {
        if !self.show_toolbar && self.notice.is_none() {
            return;
        }
        let p = theme::palette(ui);
        egui::Panel::bottom("zalor-attach-strip")
            .frame(
                egui::Frame::new()
                    .fill(p.surface)
                    .inner_margin(egui::Margin::symmetric(pad::L, pad::XS)),
            )
            .show_separator_line(true)
            .show(ui, |ui| {
                // Without the built-in toolbar the composer draws the chips.
                if self.show_toolbar
                    && let Some(cmd) = chips(ui, core.state(), conv)
                {
                    core.dispatch(cmd);
                }
                if let Some(n) = &self.notice {
                    let mut dismiss = false;
                    ui.horizontal(|ui| {
                        crate::components::note::error(ui, n);
                        dismiss = Button::text("OK").show(ui).clicked();
                    });
                    if dismiss {
                        self.notice = None;
                    }
                }
                if self.show_toolbar {
                    let mut request = None;
                    ui.horizontal(|ui| {
                        for (icon, hint, r) in [
                            (
                                icons::IMAGE,
                                t("attach.send_photos"),
                                AttachRequest::PickPhotos,
                            ),
                            (
                                icons::PAPERCLIP,
                                t("attach.attach_file"),
                                AttachRequest::AttachFile,
                            ),
                            (
                                icons::IDENTIFICATION_CARD,
                                t("attach.share_contact"),
                                AttachRequest::ShareContact,
                            ),
                            (
                                icons::SELECTION,
                                t("attach.screenshot_tip"),
                                AttachRequest::Screenshot,
                            ),
                        ] {
                            if r == AttachRequest::Screenshot && !self.capture.available() {
                                continue;
                            }
                            if IconButton::new(icon, hint).size(28.0).show(ui).clicked() {
                                request = Some(r);
                            }
                        }
                        if Button::text("STK")
                            .show(ui)
                            .on_hover_text(t("attach.send_bank"))
                            .clicked()
                        {
                            request = Some(AttachRequest::BankAccount);
                        }
                    });
                    if let Some(r) = request {
                        let ctx = ui.ctx().clone();
                        let cmd = self.request(&ctx, core.state(), conv, r);
                        core.dispatch_all(cmd);
                    }
                }
            });
    }

    fn asked_ui(&mut self, ctx: &Context, core: &mut ModelCore) {
        if self.asked.is_none() {
            self.asked = self.later.pop_front();
        }
        let Some(asked) = &self.asked else {
            return;
        };
        if core.state().account().map(|a| &a.user_id) != asked.account.as_ref() {
            self.asked = None;
            return;
        }
        let chat = core
            .state()
            .conversation(&asked.conv)
            .map(|c| c.name.clone())
            .unwrap_or_default();
        let title = match asked.how {
            How::Dropped => t("attach.drop_title"),
            How::Pasted | How::Inserted | How::InsertedFiles => t("attach.paste_title"),
            How::Picked => t("attach.pick_title"),
            How::PickedFiles => t("writing.files_title"),
        };
        let files = &asked.files;
        let (choice, ()) = crate::components::dialog::ConfirmDialog::new(
            "zalor-paste-files",
            title,
            t("outbox.send"),
        )
        .show(ctx, |ui| {
            let to = tf("attach.send_to", &[("name", &chat)]);
            ui.add(egui::Label::new(to).truncate());
            for file in files.iter().take(PASTE_LISTED) {
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                let line = match std::fs::metadata(file) {
                    Ok(m) if m.is_file() => {
                        format!("{name} · {}", crate::locale_fmt::size(m.len()))
                    }
                    _ => name.into_owned(),
                };
                ui.add(egui::Label::new(line).truncate());
            }
            if files.len() > PASTE_LISTED {
                let more = (files.len() - PASTE_LISTED).to_string();
                crate::components::note::muted(ui, tf("attach.paste_more", &[("n", &more)]));
            }
        });
        match choice {
            Some(crate::components::dialog::Choice::Confirm) => {
                if let Some(asked) = self.asked.take() {
                    if asked.how.private_copies() {
                        self.sent.add(&asked.conv, &asked.files);
                    }
                    if matches!(asked.how, How::PickedFiles | How::InsertedFiles) {
                        self.send_as_files(core, &asked.conv, asked.files);
                    } else {
                        self.send_paths(core, &asked.conv, asked.files);
                    }
                }
            }
            Some(crate::components::dialog::Choice::Cancel) => {
                // Copies a phone's picker made are thrown away with the answer.
                if let Some(asked) = self.asked.take()
                    && asked.how.private_copies()
                {
                    self.sent.add(&asked.conv, &asked.files);
                }
            }
            None => {}
        }
    }

    /// "Send contact": friends as cards, or on Android a phone contact as text.
    fn contacts_ui(&mut self, ctx: &Context, core: &mut ModelCore) {
        let Some((conv, picker)) = &mut self.contacts else {
            return;
        };
        match picker.show(ctx, core.state()) {
            ContactOutcome::Open => {}
            ContactOutcome::Cancel => self.contacts = None,
            #[cfg(any(target_os = "android", test))]
            ContactOutcome::FromPhone => {
                crate::shell::phone::pick_contact_for(core.state(), conv);
                self.contacts = None;
            }
            ContactOutcome::Send(users) => {
                let conv = conv.clone();
                self.contacts = None;
                for user in users {
                    let cmd = core
                        .state_mut()
                        .send_contact_card(&conv, &user, time_fmt::now());
                    core.dispatch_all(cmd);
                }
            }
        }
    }

    fn dialogs_ui(&mut self, ctx: &Context, core: &mut ModelCore) {
        if let Some((conv, picker)) = &mut self.docs {
            if let Some(cloud) = picker.wants_history(core.state())
                && let Some(command) = core.state_mut().load_history_of(&cloud)
            {
                core.dispatch(command);
            }
            match picker.show(ctx, core.state()) {
                PickOutcome::Open => {}
                PickOutcome::Cancel => self.docs = None,
                PickOutcome::Send(picks) => {
                    let conv = conv.clone();
                    self.docs = None;
                    if let Some(command) = core.state_mut().send_from_my_docs(&conv, &picks) {
                        core.dispatch(command);
                    }
                }
            }
        }
        self.editor_ui(ctx, core);
        self.asked_ui(ctx, core);
        self.scanner_ui(ctx, core);
        #[cfg(not(target_arch = "wasm32"))]
        self.video_edit_ui(ctx, core);
        self.contacts_ui(ctx, core);
        if let Some((conv, dialog)) = &mut self.bank {
            match dialog.show(ctx, core.state(), &self.prefs.bank_accounts) {
                BankOutcome::Open => {}
                BankOutcome::Cancel => self.bank = None,
                BankOutcome::Send(card) => {
                    let conv = conv.clone();
                    self.bank = None;
                    let cmd = core
                        .state_mut()
                        .send_bank_card(&conv, card, time_fmt::now());
                    core.dispatch_all(cmd);
                }
                BankOutcome::Save(account) => {
                    self.prefs.add_account(account);
                    self.save_prefs();
                }
                BankOutcome::Delete(i) => {
                    self.prefs.delete_account(i);
                    self.save_prefs();
                }
                BankOutcome::Update(i, account) => {
                    self.prefs.update_account(i, account);
                    self.save_prefs();
                }
                BankOutcome::MakeDefault(i) => {
                    self.prefs.make_default(i);
                    self.save_prefs();
                }
            }
        }
        if let (Some(conv), Shot::Cropping(dialog)) = &mut self.shot {
            let conv = conv.clone();
            let before = self.prefs.hide_window_on_capture;
            let outcome = dialog.show(ctx, &mut self.prefs.hide_window_on_capture);
            if before != self.prefs.hide_window_on_capture {
                self.save_prefs();
            }
            match outcome {
                CropOutcome::Open => {}
                CropOutcome::Cancel => self.shot = (None, Shot::Idle),
                CropOutcome::Retake => {
                    self.shot = (None, Shot::Idle);
                    let hide = self.prefs.hide_window_on_capture;
                    self.start_capture(ctx, &conv, hide);
                }
                CropOutcome::Send(png, dims) => {
                    self.shot = (None, Shot::Idle);
                    let photo = pick::photo_from_png("screenshot.png", png, dims);
                    let hd = self.prefs.hd_photos;
                    let cmd = core
                        .state_mut()
                        .send_photos(&conv, vec![photo], hd, time_fmt::now());
                    core.dispatch_all(cmd);
                }
                CropOutcome::Failed(e) => {
                    self.shot = (None, Shot::Idle);
                    self.notice = Some(tf("attach.err_screenshot_failed", &[("e", e.as_str())]));
                }
            }
        }
    }

    /// Behind the lock the scanner's camera stops.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn hold_camera(&mut self) {
        if let Some((_, dialog)) = &mut self.scanning {
            dialog.close_camera();
        }
    }

    fn editing_video(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.video_edit.is_some();
        #[cfg(target_arch = "wasm32")]
        false
    }

    /// Removes the trimmed copies nothing is uploading any more.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn discard_trimmed(&mut self, state: &State) {
        for file in self.trimmed.take_done(state) {
            video_edit::remove_copy(&file);
        }
    }

    #[cfg(test)]
    pub(crate) fn open_doodle(&mut self, conv: &ConvId) {
        self.doodle(conv);
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn open_video_editor(&mut self, conv: &ConvId) {
        let clip = std::env::temp_dir().join("zalor-a11y-walk-no-such-clip.mp4");
        self.video_edit = Some(video_edit::VideoEdit::new(conv, vec![clip]));
    }

    /// The video editor: photos picked with it go first.
    #[cfg(not(target_arch = "wasm32"))]
    fn video_edit_ui(&mut self, ctx: &Context, core: &mut ModelCore) {
        if self.editing.is_some() {
            return;
        }
        let Some(edit) = &mut self.video_edit else {
            return;
        };
        match edit.show(ctx) {
            video_edit::Outcome::Open => return,
            video_edit::Outcome::Cancel => {
                self.sent.add(&edit.conv, &[edit.path().to_path_buf()]);
            }
            video_edit::Outcome::Failed(e) => {
                self.notice = Some(tf("video_edit.failed", &[("e", e.as_str())]));
                self.sent.add(&edit.conv, &[edit.path().to_path_buf()]);
            }
            video_edit::Outcome::Send {
                file,
                video,
                cover_ms,
            } => {
                let copy = file != edit.path();
                let cmd = core.state_mut().send_video_with_cover(
                    &edit.conv,
                    video,
                    cover_ms,
                    time_fmt::now(),
                );
                core.dispatch_all(cmd);
                self.sent.add(&edit.conv, &[edit.path().to_path_buf()]);
                if copy {
                    self.trimmed.add(&edit.conv, &[file]);
                }
            }
        }
        if !edit.next() {
            self.video_edit = None;
        }
    }

    fn scanner_ui(&mut self, ctx: &Context, core: &mut ModelCore) {
        let Some((conv, dialog)) = &mut self.scanning else {
            return;
        };
        let conv = conv.clone();
        match dialog.show(ctx) {
            scan::ScanOutcome::Open => return,
            scan::ScanOutcome::Cancel => {}
            scan::ScanOutcome::Pictures(pages) => {
                for batch in pages.chunks(MAX_PER_SEND) {
                    let photos = batch
                        .iter()
                        .cloned()
                        .map(|(name, png, dims)| pick::photo_from_png(&name, png, dims))
                        .collect();
                    let now = time_fmt::now();
                    let cmd =
                        core.state_mut()
                            .send_photos(&conv, photos, self.prefs.hd_photos, now);
                    core.dispatch_all(cmd);
                }
            }
            scan::ScanOutcome::Pdf(bytes) => {
                let size = bytes.len() as u64;
                let source = zalor_model::MediaSource::Bytes {
                    name: "scan.pdf".to_owned(),
                    data: Arc::from(bytes),
                };
                let cmd = core
                    .state_mut()
                    .send_files(&conv, vec![(source, size)], time_fmt::now());
                core.dispatch_all(cmd);
            }
        }
        self.scanning = None;
    }

    /// The saved bank accounts that wait for their owner.
    pub(crate) fn unowned_banks(&self) -> &[store::SavedAccount] {
        &self.unowned
    }

    pub(crate) fn delete_unowned_banks(&mut self) {
        match self.store.delete_unowned() {
            Ok(()) => self.unowned.clear(),
            Err(e) => self.notice = Some(tf("attach.err_save", &[("e", e.as_str())])),
        }
    }

    /// The user says the bank accounts waiting for an owner are the signed-in account's.
    pub(crate) fn claim_banks(&mut self) {
        let Some(uid) = self.account.clone() else {
            return;
        };
        match self.store.claim(&uid) {
            Ok(()) => {
                self.prefs = self.store.load(Some(&uid));
                self.unowned = self.store.unowned();
            }
            Err(e) => self.notice = Some(tf("attach.err_save", &[("e", e.as_str())])),
        }
    }

    fn save_prefs(&mut self) {
        if let Err(e) = self.store.save(self.account.as_deref(), &self.prefs) {
            self.notice = Some(tf("attach.err_save", &[("e", e.as_str())]));
        }
    }
}

fn hd_id() -> egui::Id {
    egui::Id::unique("zalor-hd-photos")
}

fn publish_hd(ctx: &Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(hd_id(), on));
}

/// The HD choice as last published by [`AttachUi::show`], for the composer's button.
pub(crate) fn hd_shown(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(hd_id())).unwrap_or(false)
}

fn capture_id() -> egui::Id {
    egui::Id::unique("zalor-screen-capture")
}

fn publish_capture(ctx: &Context, available: bool) {
    ctx.data_mut(|d| d.insert_temp(capture_id(), available));
}

/// Whether the screen can be captured, as last published by [`AttachUi::show`].
pub(crate) fn capture_shown(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(capture_id())).unwrap_or(true)
}

/// The progress chips of `conv`'s uploads; returns a cancel command when one's × is clicked.
/// Public so the composer can draw them where it wants.
pub fn chips(ui: &mut Ui, state: &State, conv: &ConvId) -> Option<Command> {
    let mut cancel = None;
    // One that waits for its turn has no progress to show.
    let uploads: Vec<_> = state
        .uploads(conv)
        .filter(|u| !state.outbox_waiting(u.local_id))
        .cloned()
        .collect();
    if uploads.is_empty() {
        return None;
    }
    let p = theme::palette(ui);
    widgets::chip_inset().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for u in &uploads {
                egui::Frame::new()
                    .fill(p.input_bg)
                    .corner_radius(egui::CornerRadius::same(radius::LARGE))
                    .inner_margin(egui::Margin::symmetric(pad::M, pad::XS))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let name: String = if u.name.chars().count() > 24 {
                                u.name.chars().take(23).chain(['…']).collect()
                            } else {
                                u.name.clone()
                            };
                            ui.label(name);
                            ui.add(
                                egui::ProgressBar::new(u.fraction())
                                    .desired_width(80.0)
                                    .show_percentage(),
                            );
                            if IconButton::new(icons::X, t("common.cancel"))
                                .size(20.0)
                                .show(ui)
                                .clicked()
                            {
                                cancel = state.cancel_upload(u.local_id);
                            }
                        });
                    });
            }
        });
    });
    cancel
}

/// The "drop to send" hint over the window while files are dragged over it.
fn drop_overlay(ctx: &Context) {
    let rect = ctx.content_rect();
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique("zalor-drop-overlay"),
    ));
    let dark = ctx.style_of(ctx.theme()).visuals.dark_mode;
    let p = theme::palette_in(ctx, dark);
    painter.rect_filled(rect, 0.0, p.scrim);
    // The drop zone: a rounded outline inset from the window edge.
    painter.rect_stroke(
        rect.shrink(16.0),
        egui::CornerRadius::same(radius::PILL),
        egui::Stroke::new(3.0, p.primary),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        t("attach.drop_to_send"),
        theme::semibold(text::LARGE),
        crate::tokens::overlay::FG,
    );
}

#[cfg(test)]
mod tests {
    use image::RgbaImage;

    use super::*;

    fn ui() -> AttachUi {
        AttachUi::new(PrefsStore::memory(), Box::new(capture::NoCapture))
    }

    fn capturing(ui: &mut AttachUi) {
        let (_tx, rx) = mpsc::channel();
        ui.shot = (Some(ConvId::new("c")), Shot::Capturing(rx));
    }

    /// The error under the composer is about the chat it showed in.
    #[test]
    fn a_notice_is_gone_in_another_chat() {
        let mut a = ui();
        let (model, _commands) = crate::test_support::chats();
        let ctx = Context::default();
        let frame = |a: &mut AttachUi, conv: &str| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                a.show(ui, &mut model.lock(), &ConvId::new(conv));
            });
            out.textures_delta.clear();
        };
        a.say("Screenshot failed: x".into());
        frame(&mut a, "g:1");
        frame(&mut a, "g:1");
        assert!(a.notice.is_some());
        frame(&mut a, "u:2");
        assert_eq!(a.notice, None);
        assert!(!capture_shown(&ctx));
    }

    /// A failed (portal cancelled) or empty capture ends in a notice, never in a crop dialog
    /// (whose texture would have a zero side); a real one opens the dialog.
    #[test]
    fn the_screenshot_flow_survives_cancel_and_empty_captures() {
        let mut a = ui();
        capturing(&mut a);
        a.captured(Err("cancelled".into()));
        assert!(matches!(a.shot.1, Shot::Idle));
        assert_eq!(a.notice.as_deref(), Some("Screenshot failed: cancelled"));

        for (w, h) in [(0, 0), (0, 9), (9, 0)] {
            a.notice = None;
            capturing(&mut a);
            a.captured(Ok(RgbaImage::new(w, h)));
            assert!(matches!(a.shot.1, Shot::Idle), "{w}x{h}");
            assert!(
                a.notice
                    .as_deref()
                    .unwrap()
                    .starts_with("Screenshot failed")
            );
        }

        capturing(&mut a);
        a.captured(Ok(RgbaImage::new(8, 6)));
        assert!(matches!(a.shot.1, Shot::Cropping(_)));
    }

    #[test]
    fn another_accounts_bank_accounts_and_dialog_do_not_stay() {
        let mut a = ui();
        let account = |n: &str| store::SavedAccount {
            account_number: n.into(),
            ..store::SavedAccount::default()
        };
        a.set_account(Some("1"));
        a.prefs.add_account(account("111"));
        a.save_prefs();
        a.bank = Some((ConvId::new("c"), BankDialog::default()));
        // A file dialog still open: its answer must not be sent by the next account.
        let (_answer, open) = std::sync::mpsc::channel();
        a.dialogs.push((ConvId::new("c"), PickKind::Files, open));
        a.set_account(Some("2"));
        assert!(a.dialogs.is_empty());
        assert!(a.prefs.bank_accounts.is_empty() && a.bank.is_none());
        a.prefs.add_account(account("222"));
        a.save_prefs();
        a.set_account(None);
        assert!(a.prefs.bank_accounts.is_empty());
        a.set_account(Some("1"));
        assert_eq!(
            a.prefs.bank_accounts,
            [store::SavedAccount {
                is_default: true,
                ..account("111")
            }]
        );
    }
}

#[cfg(test)]
mod asked_tests;
