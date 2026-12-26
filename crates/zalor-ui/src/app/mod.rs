//! [`UiApp`]: the eframe app. Draws the shared model, runs intents and drives the window
//! lifecycle (open, close to tray, show, quit).
//!
//! Client events are applied by the model thread ([`crate::ModelThread`]), not here, so nothing
//! depends on frames being drawn. The root viewport's `logic` handles shell requests and reports the
//! status to the desktop hooks on every pass, with or without a window.

mod desktop;
mod gallery;
#[cfg(any(target_os = "android", test))]
mod resume;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use desktop::counted_unread;
#[cfg(test)]
use desktop::{counted_unread_with, left_out};
use desktop::{discard_copies, keep_snapshot};
pub(crate) mod account_watch;
mod accounts;
mod actions;
mod announce;
pub(crate) mod composers;
pub(crate) mod frame_stats;
pub mod keymap;
pub(crate) mod lifecycle;
pub(crate) mod model;
mod screens;
pub mod shortcuts;
pub(crate) mod window_state;
pub(crate) mod wiring;

use crate::ownerless::{self, Ownerless};
use crate::time_fmt::Instant;
use std::sync::Arc;

use egui::{Color32, Ui, Vec2, ViewportBuilder, ViewportCommand, ViewportId};
use zalor_model::{Command, ConvId, MsgId, Session, State, SurfaceId, Timestamp};

use crate::app_prefs::{AppPrefs, ThemeChoice};
use crate::attach::AttachUi;
use crate::backup_ui::BackupStatus;
use crate::banners::{self, BannerAction};
use crate::call_bar::{self, CallAction};
use crate::catch_up::CatchUpPage;
use crate::chat_list::ChatList;
use crate::contacts::{ContactsAction, ContactsView};
use crate::conversation::{Chrome, ConversationAction, ConversationView};
use crate::dialogs::{self, Dialog, DialogAction, DialogContext, Page};
use crate::frame_stats::FrameStats;
use crate::group_admin::GroupAdminUi;
use crate::group_call_add::AddPicker;
use crate::group_invite::GroupInviteUi;
use crate::group_tools::GroupToolsUi;
use crate::i18n::Lang;
use crate::info_panel::{self, InfoPanel};
use crate::layout::{self, LayoutMode, UiPrefs};
use crate::lifecycle::{Effect, Lifecycle, Surface};
use crate::login::{LoginAction, LoginScreen};
use crate::message_log::LogAction;
use crate::model::{ModelCore, SharedModel};
use crate::my_docs_ui::{DocsAction, MyDocs};
use crate::noti_center::{NotiAction, NotiCenter};
use crate::rail::{self, RailAction, Section};
use crate::send_to::{SendToDialog, SendToOutcome};
use crate::settings_ui::SettingsState;
use crate::shell::{Desktop, LaunchIntent, ShellRequest, ShellStatus};
use crate::shortcuts::Action;
use crate::starred_list::{StarAction, StarredList};
use crate::video_view::VideoView;
use crate::window_state::WindowState;
use crate::{image_viewer, media, theme, time_fmt};

/// The document viewport that holds the UI under a windowless root.
pub(crate) fn document_id() -> ViewportId {
    ViewportId::from_hash_of("zalor-main-window")
}

/// The login page background (light theme): a pale tint of the brand indigo.
const LOGIN_BG: Color32 = Color32::from_rgb(0xe8, 0xf3, 0xff);

/// The gap between the list header and the Contacts navigation under it.
const NAV_GAP: f32 = 7.0;

/// How many painted frames with the window open count as "the window is up" for the start guard.
const READY_FRAMES: u8 = 3;

/// Title, app id and size of the window.
#[derive(Clone)]
pub(crate) struct WindowSpec {
    pub title: String,
    pub app_id: String,
}

zalo_redact::redacted_debug!(
    struct WindowSpec {}
);

/// Behind the lock nothing plays, and no chat video keeps a decoder.
#[cfg(not(target_arch = "wasm32"))]
fn hold_videos(ctx: &egui::Context, core: &mut ModelCore) {
    // Nor do files picked in a chat head and not sent wait out the lock.
    crate::attach::drop_parked();
    crate::video_viewer::pause();
    crate::video_viewer::float::withdraw();
    let commands = crate::media::autoplay::sweep(ctx, core.state_mut(), None);
    core.dispatch_all(commands);
}

impl WindowSpec {
    const DEFAULT_SIZE: Vec2 = Vec2::new(1280.0, 760.0);

    /// The builder for a new window. `state` is the saved placement (default size and the
    /// compositor's position if `None`); `zoom` is the ui zoom the app runs with.
    pub fn builder(&self, state: Option<&WindowState>, zoom: f32) -> ViewportBuilder {
        let mut builder = ViewportBuilder::default()
            .with_title(&self.title)
            .with_app_id(&self.app_id)
            .with_min_inner_size(layout::MIN_WINDOW);
        match state {
            Some(state) => {
                let (position, size) = state.builder_units(zoom);
                builder = builder.with_inner_size(size);
                if let Some(position) = position {
                    builder = builder.with_position(position);
                }
                if state.maximized {
                    builder = builder.with_maximized(true);
                }
            }
            None => {
                builder = builder.with_inner_size(Self::DEFAULT_SIZE);
            }
        }
        builder
    }
}

mod back;
mod handoff;
#[cfg(test)]
pub(crate) use handoff::{call_question, needs_window};
mod leave;
mod link_ask;
#[cfg(any(target_os = "android", test))]
pub(crate) use link_ask::may_call;
mod popout;
pub(crate) use back::Layer;
pub(crate) use back::plain_escape;
#[cfg(any(target_os = "android", target_arch = "wasm32", test))]
pub(crate) use back::{Back, escape_key};
use leave::Leave;

#[expect(
    clippy::struct_excessive_bools,
    reason = "independent flags of the window's state"
)]
pub struct UiApp {
    model: SharedModel,
    login: LoginScreen,
    pub(crate) chat_list: ChatList,
    /// A search result's message to scroll to once its conversation has loaded, and when it
    /// was asked for.
    pending_jump: Option<((ConvId, MsgId), Timestamp)>,
    /// The jump whose message was asked from the history on this device.
    jump_asked: Option<(ConvId, MsgId)>,
    /// The Starred tab ([`Section::Starred`]).
    starred: StarredList,
    /// The Cloud storage page (My Documents).
    my_docs: MyDocs,
    /// The Gallery section ([`Section::Gallery`]).
    gallery: crate::gallery::Gallery,
    /// Downloads the gallery is to remove, waiting for the storage job to be free.
    /// The removal the storage job was given last, until it says how it went.
    gallery_removing: Option<crate::StorageRequest>,
    gallery_removals: Vec<crate::StorageRequest>,
    gallery_tried: i64,
    /// The notification center ([`crate::noti_center`]) and whether it replaces the chat list.
    noti: NotiCenter,
    noti_open: bool,
    /// The "Catch up" page ([`crate::catch_up`]) and whether it replaces the chat list.
    catch_up: CatchUpPage,
    catch_up_open: bool,
    /// The To-do board ([`Section::Todo`]).
    todo: crate::todo_ui::TodoUi,
    /// The "Auto reply" dialog.
    auto_reply: crate::autoreply_ui::AutoReplyUi,
    /// The Tools menu's dialogs ([`crate::tools_menu`]).
    tools_ui: crate::rail::ToolsUi,
    call_history: crate::calls::history::CallHistory,
    call_tools: crate::calls::call_tools::CallTools,
    open_call_tools: bool,
    /// We asked the system to keep our window out of screen pictures.
    content_protected: bool,
    /// The translation dialog ([`crate::translate_ui`]).
    translate_ui: crate::translate_ui::TranslateUi,
    /// The collections dialog ([`crate::collections_ui`]).
    collections: crate::collections_ui::CollectionsUi,
    /// The maintenance popup ([`crate::maintenance_ui`]).
    maintenance_ui: crate::maintenance_ui::MaintenanceUi,
    conversation: ConversationView,
    /// Where to take the user back to after the system ended the app.
    #[cfg(any(target_os = "android", test))]
    resume: Option<crate::resume::Place>,
    contacts: ContactsView,
    info: InfoPanel,
    /// Photos, files, cards and screenshots for the open conversation.
    attach: AttachUi,
    /// Context-menu file actions waiting on a dialog or a download.
    #[cfg(not(target_arch = "wasm32"))]
    file_jobs: crate::files::FileJobs,
    /// Poll, reminder and note dialogs.
    tools: GroupToolsUi,
    admin: GroupAdminUi,
    invite: GroupInviteUi,
    card_actions: crate::card_actions::CardActions,
    qr_scan: crate::qr_scan::QrScan,
    catalog_ui: crate::catalog_ui::CatalogUi,
    #[cfg(not(target_arch = "wasm32"))]
    export: crate::export_ui::ExportUi,
    /// Disappearing messages: the picker and the clock ([`crate::vanish_ui`]).
    vanish: crate::vanish_ui::VanishUi,
    my_profile: crate::my_profile_ui::MyProfileUi,
    /// The app lock (Zalo Lock): the lock screen and the passcode dialogs.
    lock: crate::app_lock_ui::AppLock,
    /// A call accepted from a notification while the app was locked: answered after an unlock,
    /// if it still rings.
    pending_accept: Option<u32>,
    /// The PIN question of a hidden chat something tried to open.
    hidden_gate: crate::hidden_chats::PinGate,
    /// The docked info panel's toggle (wide layout).
    info_open: bool,
    /// The info panel drawer (medium and narrow layouts), closed until the header opens it.
    info_drawer: bool,
    /// The layout of the last drawn frame.
    mode: LayoutMode,
    /// Zoom and chat-list width: applied at start, kept current, and reported to the desktop
    /// hooks when they change (`reported_prefs`).
    prefs: UiPrefs,
    reported_prefs: UiPrefs,
    /// Theme, language, notifications, start-up and mutes: edited in Settings, stored by the app
    /// (`reported_app_prefs` is what the app last had).
    app_prefs: AppPrefs,
    /// Media keys and the desktop's now-playing view.
    media: crate::media_session::MediaSession,
    reported_app_prefs: AppPrefs,
    /// The mutes as the server last had them (or as this window last sent them), to find what
    /// the user changed since ([`UiApp::sync_mutes`]).
    mutes_known: crate::mute::MuteList,
    /// What of the preferences the egui context shows now, so a change is applied once.
    applied_theme: Option<(ThemeChoice, Option<bool>)>,
    /// The accent colour, contrast and motion the visuals carry now.
    applied_look: Option<(Option<[u8; 3]>, bool, bool)>,
    /// The app supplied preferences (or the user changed them): apply them to the process.
    prefs_live: bool,
    applied_language: Option<Lang>,
    /// The Settings pages' own state, and the backup job's status as the app last reported it.
    settings_page: SettingsState,
    backup_status: BackupStatus,
    /// The Data & storage page's job and last scan, as the app last reported them.
    storage_status: crate::StorageStatus,
    /// Global shortcuts and new versions, as the app last reported them.
    desktop_info: crate::desktop_prefs::DesktopInfo,
    /// The "open this file?" question for unusual extensions.
    open_gate: crate::storage_ui::OpenGate,
    stats: FrameStats,
    /// The welcome, the crash offer and "What's new".
    notices: crate::diagnostics::welcome::Notices,
    pub(crate) section: Section,
    dialog: Option<Dialog>,
    /// The expired-session prompt is asking whether to log out.
    expired_logout: bool,
    /// Log out was asked for while messages wait to be sent.
    asking_logout: bool,
    /// A surface asked for a call in this chat (video or not).
    asking_call: Option<(ConvId, bool)>,
    /// Keeps other apps' windows off while the call question is drawn.
    overlays: handoff::OverlayGuard,
    /// The chat handed to the app by a chat view, and whether it has been on screen.
    kept_here: Option<(ConvId, bool)>,
    /// What this app's surface wants of the main window.
    surface_want: Option<crate::host::handoff::Want>,
    /// The box of the sign-out question: the imported messages go too.
    logout_imported: bool,
    lifecycle: Lifecycle,
    /// Hands focus to the window with an activation token (Wayland).
    activator: Box<dyn crate::activation::Activator>,
    window: WindowSpec,
    /// The unread count the window's title shows.
    titled_unread: u32,
    /// The screens' places in physical pixels, to keep a saved window on one of them.
    monitors: Vec<window_state::Monitor>,
    /// The saved placement was checked against the screens.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    placement_checked: bool,
    /// The builder of the open document window, kept unchanged while it is open so egui does not
    /// resize it every pass. `None` while closed.
    document: Option<ViewportBuilder>,
    /// The window's live normal placement, and what the app last stored (to report a change once).
    window_state: WindowState,
    reported_window_state: WindowState,
    /// Frames painted with the window open since startup, and whether the app was told the
    /// window is ready (after the first few frames; see [`UiApp::note_window_frame`]).
    drawn_since_open: u8,
    window_ready_sent: bool,
    /// The account settings were asked for since this sign-in.
    settings_asked: bool,
    /// Desktop integration (tray, close-to-tray, requests), if the app wired it.
    desktop: Option<Desktop>,
    started: bool,
    /// What screen readers are told.
    announcer: announce::Announcer,
    /// Conversations in windows of their own.
    popouts: popout::Popouts,
    /// The command palette (Ctrl+K).
    palette: crate::palette::Palette,
    last_status: Option<ShellStatus>,
    /// The tray's unread figures, kept until the model or the mutes change.
    counted: Option<desktop::Counted>,
    /// Effects decided outside a pass (a failed window open), applied by the next `logic`.
    pending: Vec<Effect>,
    /// The pictures of a video call.
    video: VideoView,
    /// The "add members" picker of a running group call.
    add_members: AddPicker,
    /// Launch intents (links, files, desktop actions) waiting for a signed-in, drawn window.
    launches: Vec<LaunchIntent>,
    /// Lookups that links asked for and the user has not yet allowed.
    link_ask: link_ask::LinkAsk,
    /// A call that a phone's shortcut asked for.
    call_ask: link_ask::CallAsk,
    /// The signed-in account of the last frame: what was shared to it does not outlive it.
    account: Option<String>,
    /// The latest account to be signed in, kept while nobody is: another one gets none of what
    /// this window holds for it ([`UiApp::forget_previous_account`]).
    last_account: Option<String>,
    /// The question about data without an owner was closed unanswered: not asked again in this
    /// run.
    ownerless_later: bool,
    /// Since when files to send have waited with nobody signed in.
    send_files_since: Option<i64>,
    /// A conversation a notification asked for, held while it cannot be opened: the app lock is
    /// on (opening it would mark it read behind the lock screen), or the chat list is not in yet.
    held_open: Option<HeldOpen>,
    /// The "Send to..." picker for files from "Open with".
    send_to: Option<SendToDialog>,
    /// Where the user was going when "discard the recording?" came up.
    leaving: Option<Leave>,
    /// Where the user was going when a hidden chat asked for its PIN.
    gated: Option<Leave>,
    /// The last frame showed the recording bar.
    recording_visible: bool,
    /// The account whose removal from this device is being confirmed.
    removing_account: Option<zalor_model::UserId>,
    /// The warning before a second account is being asked.
    adding_account: bool,
    /// Whoever signs in next has not been asked for the passcode yet ([`accounts`]).
    lock_due: bool,
    /// A sign-in screen that listed accounts has been up since [`Self::lock_due`].
    lock_listed: bool,
    /// The account "Log out" of the lock screen is on its way for.
    logging_out: Option<zalor_model::UserId>,
}

impl UiApp {
    /// Puts the cursor in the global search box on the next frame, showing the chat list (the
    /// Messages section, the sidebar unfolded). The shortcut registry's Ctrl+F
    /// ([`crate::shortcuts::Action::FocusSearch`]) lands here.
    pub fn focus_search(&mut self) {
        self.section = Section::Messages;
        self.prefs.sidebar_collapsed = false;
        self.chat_list.focus_search();
    }

    /// A UI over `model`, drawing into a document viewport under a windowless root.
    pub fn new(model: SharedModel) -> Self {
        Self::with_surface(
            model,
            Surface::Document,
            WindowSpec {
                title: "zalor".to_owned(),
                app_id: "zalor".to_owned(),
            },
        )
    }

    pub(crate) fn with_surface(model: SharedModel, surface: Surface, window: WindowSpec) -> Self {
        let lock = crate::app_lock_ui::AppLock::new(&zalor_model::app_lock::LockStore::default());
        Self::build(model, surface, window, lock)
    }

    /// A UI for one chat on a surface beside the main window ([`crate::host`]): it has no lock
    /// screen and cannot change whether the app is locked.
    pub(crate) fn follower(model: SharedModel) -> Self {
        let window = WindowSpec {
            title: "zalor".to_owned(),
            app_id: "zalor".to_owned(),
        };
        let lock = crate::app_lock_ui::AppLock::follower();
        Self::build(model, Surface::Document, window, lock)
    }

    #[expect(clippy::too_many_lines, reason = "one field per screen")]
    fn build(
        model: SharedModel,
        surface: Surface,
        window: WindowSpec,
        lock: crate::app_lock_ui::AppLock,
    ) -> Self {
        Self {
            model,
            login: LoginScreen::default(),
            chat_list: ChatList::default(),
            pending_jump: None,
            jump_asked: None,
            starred: StarredList::default(),
            my_docs: MyDocs::default(),
            gallery: crate::gallery::Gallery::default(),
            gallery_removing: None,
            gallery_removals: Vec::new(),
            gallery_tried: 0,
            noti: NotiCenter::default(),
            noti_open: false,
            catch_up: CatchUpPage::default(),
            catch_up_open: false,
            todo: crate::todo_ui::TodoUi::default(),
            auto_reply: crate::autoreply_ui::AutoReplyUi::default(),
            tools_ui: crate::rail::ToolsUi::default(),
            call_history: crate::calls::history::CallHistory::default(),
            call_tools: crate::calls::call_tools::CallTools::default(),
            open_call_tools: false,
            content_protected: false,
            translate_ui: crate::translate_ui::TranslateUi::default(),
            collections: crate::collections_ui::CollectionsUi::default(),
            maintenance_ui: crate::maintenance_ui::MaintenanceUi::default(),
            conversation: ConversationView::default(),
            #[cfg(any(target_os = "android", test))]
            resume: None,
            contacts: ContactsView::default(),
            info: InfoPanel::default(),
            // The composer toolbar drives the attachments and draws the upload chips.
            attach: {
                let mut attach = AttachUi::default();
                attach.show_toolbar = false;
                attach
            },
            #[cfg(not(target_arch = "wasm32"))]
            file_jobs: crate::files::FileJobs::default(),
            tools: GroupToolsUi::default(),
            admin: GroupAdminUi::default(),
            invite: GroupInviteUi::default(),
            card_actions: crate::card_actions::CardActions::default(),
            qr_scan: crate::qr_scan::QrScan::default(),
            catalog_ui: crate::catalog_ui::CatalogUi::default(),
            #[cfg(not(target_arch = "wasm32"))]
            export: crate::export_ui::ExportUi::default(),
            vanish: crate::vanish_ui::VanishUi::default(),
            my_profile: crate::my_profile_ui::MyProfileUi::default(),
            lock,
            pending_accept: None,
            hidden_gate: crate::hidden_chats::PinGate::default(),
            info_open: true,
            info_drawer: false,
            mode: LayoutMode::Wide,
            prefs: UiPrefs::default(),
            reported_prefs: UiPrefs::default(),
            app_prefs: AppPrefs::default(),
            media: crate::media_session::MediaSession::default(),
            reported_app_prefs: AppPrefs::default(),
            mutes_known: crate::mute::MuteList::default(),
            applied_theme: None,
            applied_look: None,
            prefs_live: false,
            applied_language: None,
            settings_page: SettingsState::default(),
            backup_status: BackupStatus::default(),
            storage_status: crate::StorageStatus::default(),
            desktop_info: crate::desktop_prefs::DesktopInfo::default(),
            expired_logout: false,
            asking_logout: false,
            asking_call: None,
            overlays: handoff::OverlayGuard::default(),
            kept_here: None,
            surface_want: None,
            logout_imported: false,
            open_gate: crate::storage_ui::OpenGate::default(),
            stats: FrameStats::from_env(),
            notices: crate::diagnostics::welcome::Notices::new(crate::diagnostics::dir()),
            section: Section::default(),
            dialog: None,
            launches: Vec::new(),
            link_ask: link_ask::LinkAsk::default(),
            call_ask: link_ask::CallAsk::default(),
            account: None,
            last_account: None,
            ownerless_later: false,
            send_files_since: None,
            held_open: None,
            send_to: None,
            leaving: None,
            gated: None,
            recording_visible: false,
            removing_account: None,
            adding_account: false,
            lock_due: true,
            lock_listed: false,
            logging_out: None,
            lifecycle: Lifecycle::new(surface),
            activator: Box::<crate::activation::NativeActivator>::default(),
            window,
            document: None,
            titled_unread: 0,
            monitors: Vec::new(),
            #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
            placement_checked: false,
            window_state: WindowState::default(),
            reported_window_state: WindowState::default(),
            drawn_since_open: 0,
            window_ready_sent: false,
            settings_asked: false,
            desktop: None,
            started: false,
            announcer: announce::Announcer::default(),
            popouts: popout::Popouts::default(),
            palette: crate::palette::Palette::default(),
            last_status: None,
            counted: None,
            pending: Vec::new(),
            video: VideoView::default(),
            add_members: AddPicker::default(),
        }
    }

    /// Adds desktop integration: the app's [`crate::DesktopHooks`] and its request channel.
    #[must_use]
    pub fn with_desktop(mut self, desktop: Desktop) -> Self {
        self.desktop = Some(desktop);
        self
    }

    /// Starts with the saved placement of the main window (see [`crate::LaunchOptions::window`]).
    /// The window's builder restores it, and changes are reported to the hooks as they happen.
    #[must_use]
    pub fn with_window_state(mut self, state: WindowState) -> Self {
        self.window_state = state.sanitized();
        self.reported_window_state = self.window_state;
        self
    }

    /// Starts with the layout preferences the app saved. The caller applies the zoom to the
    /// egui context ([`crate::launch`] does).
    #[must_use]
    pub fn with_prefs(mut self, prefs: UiPrefs) -> Self {
        self.prefs = prefs.sanitized();
        self.reported_prefs = self.prefs;
        self.info_open = self.prefs.info_open;
        crate::host::HostPrefs::shared().publish_zoom(self.prefs.zoom);
        self
    }

    /// The welcome, the crash offer and "What's new" with their marks in `dir`.
    #[cfg(test)]
    pub(crate) fn keep_marks_in(&mut self, dir: std::path::PathBuf) {
        self.notices = crate::diagnostics::welcome::Notices::new(Some(dir));
    }

    /// Starts with the app preferences the app stored (the theme and language are already in
    /// effect, see [`crate::launch`]).
    #[must_use]
    pub fn with_app_prefs(mut self, prefs: AppPrefs) -> Self {
        self.prefs_live = true;
        self.applied_theme = None;
        self.applied_language = Some(prefs.effective_language());
        self.reported_app_prefs = prefs.clone();
        self.mutes_known = (*prefs.mutes).clone();
        // A stored passcode locks the window from the first frame.
        self.lock = crate::app_lock_ui::AppLock::new(&prefs.app_lock);
        crate::restored_lock::note_all(&prefs.app_lock);
        crate::host::HostPrefs::shared().publish(&prefs);
        self.app_prefs = prefs;
        self
    }

    /// The current layout preferences.
    pub fn prefs(&self) -> UiPrefs {
        self.prefs
    }

    pub fn model(&self) -> &SharedModel {
        &self.model
    }

    #[cfg(test)]
    pub(crate) fn video_view(&self) -> &VideoView {
        &self.video
    }

    #[cfg(test)]
    pub(crate) fn video_view_mut(&mut self) -> &mut VideoView {
        &mut self.video
    }

    /// Whether the window is open (declared document, or mapped root window).
    pub fn window_open(&self) -> bool {
        self.lifecycle.is_open()
    }

    /// Whether quitting was requested.
    pub fn quitting(&self) -> bool {
        self.lifecycle.is_quitting()
    }

    /// Notes where the screens are while no window is open (before the first one, and while in
    /// the tray). A windowed root that starts where no screen is any more is moved onto one.
    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    fn watch_screens(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.placement_checked && self.lifecycle.is_open() {
            return;
        }
        let Some(window) = frame.winit_window() else {
            return;
        };
        self.monitors = window
            .available_monitors()
            .map(|m| window_state::Monitor {
                position: [m.position().x, m.position().y],
                size: [m.size().width, m.size().height],
            })
            .collect();
        if std::mem::replace(&mut self.placement_checked, true) {
            return;
        }
        if let Surface::Root { .. } = self.lifecycle.surface()
            && let Ok(at) = window.outer_position()
        {
            let mut state = self.window_state;
            state.position = Some([at.x, at.y]);
            let size = window.outer_size();
            state.size = [size.width, size.height];
            if !state.keep_on_screen(&self.monitors)
                && let Some(to) = state.centred_on(&self.monitors)
            {
                let scale = ctx.pixels_per_point().max(0.1);
                #[expect(clippy::cast_precision_loss, reason = "screen coordinates")]
                let to = egui::pos2(to[0] as f32, to[1] as f32) / scale;
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(to));
            }
        }
    }

    fn close_to_tray(desktop: &mut Option<Desktop>) -> bool {
        desktop.as_mut().is_some_and(|d| d.hooks.close_to_tray())
    }

    /// Counts painted frames with the window open and tells the hooks once the window is up
    /// (the start guard then knows the start got somewhere and clears its marker).
    fn note_window_frame(&mut self) {
        if self.window_ready_sent {
            return;
        }
        let painted = self.lifecycle.is_open()
            && match self.lifecycle.surface() {
                Surface::Document => self.document.is_some(),
                Surface::Root { .. } => true,
            };
        if !painted {
            return;
        }
        self.drawn_since_open = self.drawn_since_open.saturating_add(1);
        if self.drawn_since_open < READY_FRAMES {
            return;
        }
        self.window_ready_sent = true;
        if let Some(desktop) = &mut self.desktop {
            desktop.hooks.window_ready();
        }
    }

    /// Carries out lifecycle effects and asks for another root pass, which (un)declares the
    /// document to match.
    fn apply_effects(&mut self, ctx: &egui::Context, effects: Vec<Effect>) {
        let target = match self.lifecycle.surface() {
            Surface::Document => document_id(),
            Surface::Root { .. } => ViewportId::ROOT,
        };
        for effect in effects {
            match effect {
                Effect::Window(command) => ctx.send_viewport_cmd_to(target, command),
                Effect::Activate(token) => {
                    // Needs the window to exist; a window still being created gets the
                    // compositor's own focus for a new window.
                    if !self.activator.activate(target, &token) {
                        log::debug!("no way to present the activation token for {target:?}");
                    }
                }
                Effect::Exit => ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close),
            }
        }
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    /// The chat list needs one of the account's settings (the Focused / Other split), so they
    /// are asked for once per sign-in; the Settings pages ask again after a failure.
    fn load_account_settings(&mut self, core: &mut ModelCore) {
        if !matches!(core.state().session(), Session::SignedIn(_)) {
            self.settings_asked = false;
        } else if !self.settings_asked {
            self.settings_asked = true;
            let load = core.state_mut().request_privacy();
            core.dispatch_all(load);
        }
    }

    /// Whether an account is signed in, and the unread count its badge shows.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn web_status(
        &self,
        ctx: &egui::Context,
    ) -> (bool, u32, Option<ConvId>, bool, bool) {
        let core = self.model.lock();
        let state = core.state();
        let now = time_fmt::now().millis();
        (
            state.account().is_some(),
            counted_unread(state, &self.app_prefs.mutes, now).0,
            state.active().cloned(),
            self.chat_on_screen(ctx, &core).is_some(),
            state
                .active()
                .is_some_and(|conv| self.conversation.composer().takes_pictures(state, conv)),
        )
    }

    /// Puts the app preferences into effect: the theme and the language of the whole process.
    fn apply_app_prefs(&mut self, ctx: &egui::Context) {
        let system = self
            .desktop
            .as_mut()
            .and_then(|d| d.hooks.system_appearance());
        // The web has no desktop side: the page tells the browser's preferences.
        #[cfg(target_arch = "wasm32")]
        let system = system.or_else(crate::platform::web_bridge::system_appearance);
        let system = system.unwrap_or_default();
        let theme = (self.app_prefs.theme, system.dark);
        if self.applied_theme != Some(theme) {
            self.applied_theme = Some(theme);
            ctx.set_theme(theme.0.preference_with(theme.1));
        }
        let access = &self.app_prefs.access;
        let look = (
            system.accent,
            access.high_contrast || system.high_contrast == Some(true),
            access.reduce_motion || system.reduced_motion == Some(true),
        );
        if self.applied_look != Some(look) {
            self.applied_look = Some(look);
            crate::theme::apply_accent(ctx, look.0);
            crate::look::set_access(ctx, look.1, look.2);
        }
        let lang = self.app_prefs.effective_language();
        if self.applied_language != Some(lang) {
            self.applied_language = Some(lang);
            crate::i18n::set_language(lang);
            ctx.request_repaint();
        }
    }

    /// Hands changed preferences to the app, and takes changes the app made (the tray menu).
    /// Without desktop hooks nothing is stored or applied: the window keeps its defaults. The
    /// web has none either, but what is set there, or by the browser, holds for the visit.
    fn sync_app_prefs(&mut self, ctx: &egui::Context) {
        let Some(desktop) = &mut self.desktop else {
            #[cfg(target_arch = "wasm32")]
            self.apply_app_prefs(ctx);
            return;
        };
        if self.app_prefs != self.reported_app_prefs {
            desktop.hooks.app_prefs_changed(&self.app_prefs);
            self.reported_app_prefs = self.app_prefs.clone();
            self.prefs_live = true;
        } else if let Some(stored) = desktop.hooks.app_prefs() {
            self.prefs_live = true;
            if stored != self.reported_app_prefs {
                // The app changed them (the tray menu): not a mute decision of the user.
                self.mutes_known = (*stored.mutes).clone();
                self.app_prefs = stored.clone();
                self.reported_app_prefs = stored;
            }
        }
        if self.prefs_live {
            crate::host::HostPrefs::shared().publish(&self.app_prefs);
            self.apply_app_prefs(ctx);
        }
    }

    /// Declares the document window while the lifecycle says it is open.
    fn show_document(&mut self, ctx: &egui::Context) {
        if !self.lifecycle.is_open() {
            if self.document.take().is_some() {
                log::debug!("main window closed; the app stays in the tray");
            }
            return;
        }
        if self.document.is_none() {
            // The saved placement (if any) and the zoom it was saved under. A screen that is
            // gone takes the position with it.
            let mut state = self.window_state;
            state.keep_on_screen(&self.monitors);
            let builder = self.window.builder(Some(&state), self.prefs.zoom);
            self.document = Some(builder.with_title(self.title()));
        }
        let Some(builder) = self.document.clone() else {
            return;
        };
        // `None` while eframe has blocked a failed open; `on_viewport_open_failed` handles it.
        let _ = ctx.try_show_viewport_immediate(document_id(), builder, |ui, _class| {
            self.document_ui(ui);
        });
    }

    fn document_ui(&mut self, ui: &mut Ui) {
        let (focused, minimized, close_requested) = ui.input(|i| {
            let viewport = i.viewport();
            self.window_state.observe(
                viewport.outer_rect.map(|r| r.min),
                viewport.inner_rect.map(|r| r.size()),
                i.viewport_rect().size(),
                viewport.minimized,
                viewport.maximized,
                viewport.fullscreen,
                viewport.native_pixels_per_point,
                i.pixels_per_point,
            );
            (
                viewport.focused.unwrap_or(i.focused),
                viewport.minimized,
                viewport.close_requested(),
            )
        });
        if let Some(effect) = self.lifecycle.observe(Some(focused), minimized) {
            self.apply_effects(ui.ctx(), vec![effect]);
        }
        if close_requested {
            let desktop = &mut self.desktop;
            let effects = self
                .lifecycle
                .close_requested(|| Self::close_to_tray(desktop));
            self.apply_effects(ui.ctx(), effects);
            self.sync();
            if !self.lifecycle.is_open() {
                let mut core = self.model.lock();
                core.call_intent(|state| state.set_talking(false));
                core.video().set_unseen(!self.video.popped());
                return;
            }
        }
        self.sync();
        self.draw(ui);
    }

    /// The composer's and the message log's preferences, and what they changed last frame.
    fn push_chat_prefs(&mut self, ctx: &egui::Context) {
        if crate::chat_prefs::take_suggestions_off(ctx) {
            self.app_prefs.sticker_suggest = false;
        }
        crate::composer::set_sticker_suggest(ctx, self.app_prefs.sticker_suggest);
        crate::chat_prefs::set_react_button(ctx, self.app_prefs.react_button);
        if let Some(emoji) = crate::reactions::take_quick_choice(ctx) {
            self.app_prefs.quick_reaction = emoji;
        }
        crate::reactions::set_quick(ctx, &self.app_prefs.quick_reaction);
        if let Some(emoji) = crate::emoji_picker::take_changed(ctx) {
            self.app_prefs.emoji = emoji;
        }
        crate::emoji_picker::hand_over(ctx, self.app_prefs.emoji.clone());
        crate::msg_menu::set_double_click_reply(ctx, self.app_prefs.double_click_reply);
        crate::composer::set_suggest_mentions(ctx, self.app_prefs.suggest_mentions);
        crate::chat_prefs::set(ctx, self.app_prefs.chat);
        crate::screenshot_keys::set(ctx, self.app_prefs.screenshot_keys);
        crate::keymap::set(ctx, &self.app_prefs.access.keys);
        crate::chat_bg::set(ctx, self.app_prefs.avatar_background);
        crate::look::set(ctx, &self.app_prefs.look, &self.app_prefs.chat_backdrops);
        crate::theme::use_accent(ctx, self.app_prefs.look.accent);
    }

    /// The crash offer and "What's new", over the main window only.
    fn main_notices(&mut self, ctx: &egui::Context, core: &ModelCore) {
        // Not over an open chat's composer, a dialog or a call.
        let busy = self.dialog.is_some()
            || core.state().active().is_some()
            || core.state().call().is_some();
        if let Some(view) = self.notices.over_main(ctx, busy) {
            crate::diagnostics::page::open(ctx, view);
            self.dialog = Some(Dialog::Settings(Page::Help));
        }
    }

    /// Ends a reading aloud: what it reads may not be heard any more.
    fn stop_reading(&mut self, ctx: &egui::Context) {
        let hooks = self.desktop.as_mut().map(|d| d.hooks.as_mut());
        crate::speech_ui::stop(ctx, hooks);
    }

    /// What every screen needs, whichever is drawn.
    fn before_screen(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        let before = self.account.clone();
        self.follow_account(ctx, core);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(command) = crate::video_viewer::float::frame(
            ctx,
            core.state_mut(),
            self.lock.is_locked(),
            crate::calls::picture_in_picture(),
        ) {
            core.dispatch(command);
        }
        // A voice message of the account that left does not play on.
        if before.is_some() && before != self.account {
            crate::voice::with_deck(ctx, |deck| {
                deck.pause();
                deck.control(zalor_model::media_hub::MediaControl::Stop);
            });
            self.stop_reading(ctx);
        }
        // What the phone's other apps may have of zalor, the lock screen's frames included.
        #[cfg(any(target_os = "android", test))]
        {
            let lock = &self.app_prefs.app_lock;
            let passcode = core
                .state()
                .account()
                .is_some_and(|a| lock.get(a.user_id.as_str()).is_some());
            let ask = crate::shell::phone::frame(ctx, core.state_mut(), passcode);
            core.dispatch_all(ask);
        }
        // The sign-in screens and the lock have it too, not only what comes after them.
        crate::theme::use_accent(ctx, self.app_prefs.look.accent);
        crate::diagnostics::report::observe(core.state());
        // Before anything is drawn: the first frame must not fetch what should wait.
        crate::media::set_hold_foreign(ctx, !self.app_prefs.pictures_from_anywhere);
    }

    /// The videos playing by themselves in the chat, then the player over (or beside) the app.
    #[cfg(not(target_arch = "wasm32"))]
    fn draw_videos(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        let downloads = Some(&self.app_prefs.files);
        let commands = crate::media::autoplay::sweep(ctx, core.state_mut(), downloads);
        core.dispatch_all(commands);
        self.show_video(ctx, core);
    }

    /// The open video, if any.
    #[cfg(not(target_arch = "wasm32"))]
    fn show_video(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        match crate::video_viewer::show(ctx, core.state_mut()) {
            Some(crate::video_viewer::VideoAction::Command(command)) => core.dispatch(*command),
            Some(crate::video_viewer::VideoAction::OpenExternally { url, name }) => {
                // A video is named by its sender: the same question as any other file.
                if self.open_gate.allows(&self.app_prefs.files, &url, &name) {
                    let command = core.state_mut().open_file(&url, &name);
                    core.dispatch_all(command);
                    // Ours does not float beside the other program's.
                    crate::video_viewer::pause();
                }
            }
            None => {}
        }
        crate::video_viewer::float::publish(ctx, core.state(), self.lock.is_locked());
    }

    /// What was picked for sending: what is still being looked into or asked about, then the
    /// copies nothing needs any more.
    fn tidy_sent(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        #[cfg(not(target_arch = "wasm32"))]
        self.attach.poll_videos(ctx, core);
        #[cfg(target_arch = "wasm32")]
        let _ = ctx;
        // A copy whose video is still being looked into is not uploading yet, and is needed.
        if !self.attach.holding_files() {
            discard_copies(&self.attach.sent.take_done(core.state()));
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.attach.discard_trimmed(core.state());
    }

    /// Draws the whole window.
    pub fn draw(&mut self, ui: &mut Ui) {
        let started = Instant::now();
        layout::zoom_keys(ui.ctx());
        self.escape(ui.ctx());
        let model = self.model.clone();
        let mut core = model.lock();
        let lock_wait = started.elapsed();
        self.before_screen(ui.ctx(), &mut core);
        crate::mute::publish(ui.ctx(), &self.app_prefs.mutes);
        crate::mute::publish_exceptions(
            ui.ctx(),
            &self.app_prefs.mute_exceptions,
            self.app_prefs.notify.muted_mentions,
        );
        if crate::calls::picture_in_picture() {
            core.call_intent(|state| state.set_talking(false));
            self.picture_in_picture(ui, &mut core);
            drop(core);
            self.end_frame(ui, started, lock_wait);
            return;
        }
        if self.lock_gate(ui, &mut core) {
            self.call_tools_locked(ui.ctx(), &mut core);
            self.stop_reading(ui.ctx());
            self.qr_scan.close_camera();
            // Text read from a picture is not kept behind the lock.
            crate::ocr::clear(ui.ctx());
            // Nothing said before the lock is left to be read behind it.
            self.announcer.clear();
            #[cfg(not(target_arch = "wasm32"))]
            {
                hold_videos(ui.ctx(), &mut core);
                self.attach.hold_camera();
            }
            // A question left open behind the lock is not asked again after it.
            self.expired_logout = false;
            self.asking_call = None;
            #[cfg(not(target_arch = "wasm32"))]
            self.export.lock();
            // The desktop keeps showing what was last published: say it again, without names.
            self.media_frame(ui.ctx(), &mut core, true);
            self.drive_gallery(ui.ctx(), &mut core);
            drop(core);
            self.end_frame(ui, started, lock_wait);
            return;
        }
        if self.gate_after_lock(ui, &mut core) {
            drop(core);
            self.end_frame(ui, started, lock_wait);
            return;
        }
        if matches!(core.state().session(), Session::SignedIn(_)) {
            self.open_held(&mut core);
            self.keep_popouts_apart(&mut core);
            self.main_screen_with_box(ui, &mut core);
            let now = time_fmt::now().millis();
            let on_screen = self.chat_on_screen(ui.ctx(), &core);
            self.announcer.scrolled_up = on_screen
                .as_ref()
                .is_some_and(|c| !self.conversation.at_newest(c));
            self.announcer
                .show(ui, &core, &self.app_prefs.mutes, on_screen.as_ref(), now);
            // What the main window just opened may be a chat that has its own.
            self.keep_popouts_apart(&mut core);
            self.show_popouts(ui.ctx(), &mut core);
            self.main_notices(ui.ctx(), &core);
            // After every dialog and viewer, so that a password field in one is seen at once.
            self.call_tools(ui.ctx(), &mut core);
            let in_view = self.chat_in_view(ui.ctx(), &core);
            core.set_in_view(in_view);
        } else {
            self.popouts = popout::Popouts::default();
            self.announcer.clear();
            crate::ocr::clear(ui.ctx());
            core.set_watched(None);
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(command) = crate::video_viewer::close(ui.ctx(), core.state_mut()) {
                core.dispatch(command);
            }
            self.signed_out_screen(ui, &mut core);
        }
        self.expired_prompt(ui.ctx(), &mut core);
        self.logout_prompt(ui.ctx(), &mut core);
        if let Some(action) = image_viewer::show(ui.ctx(), core.state()) {
            self.viewer_action(action, &mut core);
        }
        crate::ocr::dialog::show(ui.ctx());
        #[cfg(not(target_arch = "wasm32"))]
        {
            let commands = self.file_jobs.poll(ui.ctx(), core.state_mut());
            core.dispatch_all(commands);
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.draw_videos(ui.ctx(), &mut core);
        if self.contacts.dialog(ui.ctx(), &mut core).is_some() {
            self.section = Section::Messages;
        }
        if matches!(core.state().session(), Session::SignedIn(_)) {
            self.run_launches(ui.ctx(), &mut core);
            self.run_handoff(ui.ctx(), &mut core);
        }
        self.drive_gallery(ui.ctx(), &mut core);
        self.tidy_sent(ui.ctx(), &mut core);
        self.after_screen(ui.ctx(), &mut core);
        self.popouts.show_main_for_dialogs(ui.ctx());
        drop(core);
        self.end_frame(ui, started, lock_wait);
    }

    /// The window's screens, its message box among the ones that may write in the chat shown.
    fn main_screen_with_box(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        let shown = core.state().active().cloned();
        let in_front = ui.input(|i| i.viewport().focused != Some(false));
        self.hold_composer(core, SurfaceId::POPOUTS, shown.as_ref(), in_front);
        self.main_screen(ui, core);
        if let Some(conv) = core.state().active().cloned() {
            self.report_composer(core, SurfaceId::POPOUTS, &conv);
        }
    }

    /// Whether something else than the window's screens is up, past the app lock.
    fn gate_after_lock(&mut self, ui: &mut Ui, core: &mut ModelCore) -> bool {
        if self.restored_lock_gate(ui, core) {
            core.set_in_view(false);
            return true;
        }
        // Nothing of the account that is being left is shown or typed into.
        let switching = core.state().switching_accounts();
        if switching {
            accounts::switching_screen(ui);
        }
        switching
    }

    /// The desktop's media controls: applies their keys and says what is on.
    fn media_frame(&mut self, ctx: &egui::Context, core: &mut ModelCore, locked: bool) {
        let pause = self.app_prefs.pause_media_in_calls;
        let keys = self.media.frame(ctx, core.state_mut(), pause, locked);
        core.dispatch_all(keys);
    }

    /// What follows a drawn screen: what it asked for, and what it changed.
    fn after_screen(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        self.load_account_settings(core);
        let fetches = media::after_frame(ctx, core.state_mut());
        core.dispatch_all(fetches);
        let fetches = crate::voice::after_frame(ctx, core.state_mut());
        core.dispatch_all(fetches);
        let fetches = crate::sticker_view::after_frame(ctx, core.state_mut());
        core.dispatch_all(fetches);
        self.push_chat_prefs(ctx);
        crate::attach::sweep_parked(core.state());
        core.state_mut()
            .set_photo_search(self.app_prefs.chat.photo_search);
        let read = crate::ocr::index::tick(ctx, core.state_mut());
        core.dispatch_all(read);
        core.state_mut()
            .set_typing_shown(self.app_prefs.show_typing);
        if let Some(mode) = crate::composer::take_sheet_paste(ctx) {
            self.app_prefs.sheet_paste = mode;
        }
        crate::composer::set_sheet_paste(ctx, self.app_prefs.sheet_paste);
        self.media_frame(ctx, core, false);
        let widgets = crate::widget_card::revision();
        let fetches = crate::widget_card::after_frame(core.state_mut());
        if widgets != crate::widget_card::revision() {
            // A card's layout arrived: the rows with its fallback are measured again.
            ctx.request_repaint();
        }
        core.dispatch_all(fetches);
        crate::emoji_art::keep(ctx, core.state());
    }

    /// What waits for an owner; `history` is whether imported messages do.
    fn ownerless(&self, history: bool) -> Ownerless {
        Ownerless::of(
            self.app_prefs.unowned.as_deref(),
            self.attach.unowned_banks(),
            history,
        )
    }

    /// Asks the signed-in account, once, whether what an earlier version saved is its own.
    fn ask_ownerless(&mut self, ctx: &egui::Context, state: &State) {
        if self.dialog.is_some()
            || self.ownerless_later
            || state.session_expired()
            // It would lie over the buttons of a call.
            || state.call().is_some()
            || self.account.is_none()
            || self.app_prefs.account != self.account
        {
            return;
        }
        let found = self.ownerless(false);
        if !found.askable() || self.app_prefs.unowned_declined == found.mark() {
            return;
        }
        match ownerless::ask(ctx, &found) {
            Some(ownerless::Answer::Mine) => self.claim_ownerless(),
            Some(ownerless::Answer::NotMine) => self.app_prefs.unowned_declined = found.mark(),
            Some(ownerless::Answer::Later) => self.ownerless_later = true,
            None => return,
        }
        ctx.request_repaint();
    }

    fn claim_ownerless(&mut self) {
        self.attach.claim_banks();
        self.app_prefs.claim_unowned();
    }

    fn delete_ownerless(&mut self) {
        self.attach.delete_unowned_banks();
        // Written over with nothing: the settings never remove a file.
        if self.app_prefs.unowned.is_some() {
            self.app_prefs.unowned = Some(Arc::default());
        }
        if self.backup_status.unowned_history
            && let Some(desktop) = &mut self.desktop
        {
            desktop
                .hooks
                .backup_request(crate::BackupRequest::DeleteUnownedHistory, None);
        }
    }

    /// Signing out removes the account's files, so it is asked about first.
    fn logout_prompt(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        if !self.asking_logout {
            return;
        }
        let unsent = core.state().outbox().len();
        let imported = &mut self.logout_imported;
        match crate::app_lock_ui::confirm_logout(ctx, "zalor-logout-confirm", unsent, imported) {
            Some(crate::components::dialog::Choice::Confirm) => {
                self.asking_logout = false;
                actions::sign_out(core, self.logout_imported);
            }
            Some(crate::components::dialog::Choice::Cancel) => self.asking_logout = false,
            None => {}
        }
    }

    /// Over everything once the server has ended the session: log in again, or log out, which
    /// removes the account's files.
    fn expired_prompt(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        if !core.state().session_expired() {
            self.expired_logout = false;
            return;
        }
        match dialogs::session_expired(ctx, core.state()) {
            Some(dialogs::Expired::LogIn) => {
                if let Some(command) = core.state_mut().log_in_again() {
                    core.dispatch(command);
                }
            }
            Some(dialogs::Expired::LogOut) => {
                self.expired_logout = true;
                self.logout_imported = false;
            }
            Some(dialogs::Expired::Switch(command)) => self.account_command(core, command),
            None => {}
        }
        if self.expired_logout {
            let unsent = core.state().outbox().len();
            let id = "zalor-expired-logout-confirm";
            let imported = &mut self.logout_imported;
            match crate::app_lock_ui::confirm_logout(ctx, id, unsent, imported) {
                Some(crate::components::dialog::Choice::Confirm) => {
                    self.expired_logout = false;
                    actions::sign_out(core, self.logout_imported);
                }
                Some(crate::components::dialog::Choice::Cancel) => self.expired_logout = false,
                None => {}
            }
        }
    }

    /// What is drawn without an account.
    fn signed_out_screen(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        self.dialog = None;
        self.call_history.close();
        self.call_tools.close();
        // Its chats are the account that left.
        self.drop_send_to();
        // Not while the session is still being restored: that is when a tap on a notification
        // that started the app waits.
        if matches!(core.state().session(), Session::QrLogin(_)) {
            self.held_open = None;
        }
        self.expire_waiting(ui.ctx(), time_fmt::now().millis());
        Self::signed_out_banners(ui, core);
        let fill = if ui.visuals().dark_mode {
            theme::DARK.chat_bg
        } else {
            LOGIN_BG
        };
        self.notices.signed_out(ui, core.state(), fill);
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(fill))
            .show(ui, |ui| {
                // Only once it is sure a sign-in is needed, not while one is restored.
                let asking = matches!(core.state().session(), Session::QrLogin(_));
                let mut language = None;
                if asking && self.notices.welcome(ui, &mut language) {
                    if let Some(lang) = language {
                        self.app_prefs.language = Some(lang);
                        crate::i18n::set_language(lang);
                    }
                } else {
                    self.login_screen(ui, core);
                }
            });
    }

    /// When the account signs out, drops what was waiting to be sent from it: a share must not
    /// turn up for whoever signs in next.
    fn follow_account(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        Self::clean_up_departed(core);
        let account = match core.state().session() {
            Session::SignedIn(account) => Some(account.user_id.as_str().to_owned()),
            _ => None,
        };
        if self.account.is_some() && self.account != account {
            #[cfg(not(target_arch = "wasm32"))]
            self.export.reset();
            self.drop_send_to();
            self.drop_send_files();
            self.held_open = None;
            // The next account must not find it.
            self.conversation.composer_mut().drop_recording();
            self.leaving = None;
            self.gated = None;
            // Its report and check notes are removed from the disk with the sign-out.
            self.settings_page.help = crate::diagnostics::page::HelpState::default();
            self.close_account_overlays(ctx, core);
        }
        // Signed out, not just expired: the same account signing in again starts fresh too.
        if self.account.is_some()
            && self.account != account
            && core
                .state()
                .signed_out_by_user()
                .map(zalor_model::UserId::as_str)
                == self.account.as_deref()
        {
            self.forget_previous_account();
        }
        if let Some(account) = &account
            && self.last_account.as_ref() != Some(account)
        {
            if self.last_account.is_some() {
                self.forget_previous_account();
            }
            self.last_account = Some(account.clone());
        }
        self.attach.set_account(account.as_deref());
        self.follow_account_prefs(account.as_deref());
        self.cover_accounts(core, account.as_deref());
        self.account = account;
    }

    /// What an account that left had in the process, beside what each window holds: once,
    /// whichever window or surface sees it first.
    pub(crate) fn clean_up_departed(core: &mut ModelCore) {
        if !core.take_departed() {
            return;
        }
        crate::leaving::left();
        discard_copies(&crate::platform::drop_shares());
        if let Some(platform) = crate::platform::get() {
            platform.forget_handed_out();
        }
    }

    /// What lies over the window, plays or waits for an answer on behalf of the account that
    /// is leaving: none of it may act once another one is signed in.
    fn close_account_overlays(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        image_viewer::close(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(command) = crate::video_viewer::close(ctx, core.state_mut()) {
            core.dispatch(command);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = core;
        crate::voice::forget();
        crate::msg_select::forget(ctx);
        self.qr_scan.close_camera();
        self.attach.forget();
        #[cfg(not(target_arch = "wasm32"))]
        self.file_jobs.forget();
        self.open_gate = crate::storage_ui::OpenGate::default();
        self.expired_logout = false;
        self.removing_account = None;
        self.adding_account = false;
    }

    /// What the views hold in memory is the previous account's: unsent text and recent emoji
    /// in the composer, searches, open forms and lists. Conversation ids repeat across
    /// accounts (a friend or a group of both), so none of it may stay.
    fn forget_previous_account(&mut self) {
        self.conversation = ConversationView::default();
        self.chat_list = ChatList::default();
        self.palette = crate::palette::Palette::default();
        self.popouts = popout::Popouts::default();
        self.contacts = ContactsView::default();
        self.info = InfoPanel::default();
        self.starred = StarredList::default();
        self.catch_up = CatchUpPage::default();
        self.catch_up_open = false;
        self.my_docs = MyDocs::default();
        self.gallery = crate::gallery::Gallery::default();
        self.noti = NotiCenter::default();
        self.todo = crate::todo_ui::TodoUi::default();
        self.auto_reply = crate::autoreply_ui::AutoReplyUi::default();
        self.tools_ui = crate::rail::ToolsUi::default();
        self.translate_ui = crate::translate_ui::TranslateUi::default();
        self.collections = crate::collections_ui::CollectionsUi::default();
        self.tools = GroupToolsUi::default();
        self.admin = GroupAdminUi::default();
        self.invite = GroupInviteUi::default();
        self.card_actions = crate::card_actions::CardActions::default();
        self.qr_scan = crate::qr_scan::QrScan::default();
        self.catalog_ui = crate::catalog_ui::CatalogUi::default();
        self.vanish = crate::vanish_ui::VanishUi::default();
        self.my_profile = crate::my_profile_ui::MyProfileUi::default();
        self.add_members = AddPicker::default();
        self.settings_page = SettingsState::default();
        self.ownerless_later = false;
        self.pending_jump = None;
        self.noti_open = false;
        self.dialog = None;
        self.link_ask = link_ask::LinkAsk::default();
        self.call_ask = link_ask::CallAsk::default();
        self.call_history.close();
        self.call_tools.close();
        self.hidden_gate = crate::hidden_chats::PinGate::default();
        self.gated = None;
        self.pending_accept = None;
    }

    /// Shows the account's own mutes, quick contacts and the like. What another account muted
    /// is not a decision to send to this one's server ([`Self::sync_mutes`]).
    fn follow_account_prefs(&mut self, account: Option<&str>) {
        if self.app_prefs.switch_account(account) {
            self.mutes_known = (*self.app_prefs.mutes).clone();
        }
    }

    /// While nobody is signed in: what was shared or handed over to send is kept for
    /// [`crate::platform::SIGNED_OUT_SHARE_MS`] only.
    fn expire_waiting(&mut self, ctx: &egui::Context, now: i64) {
        let (files, mut next) = crate::platform::shares_wait_signed_out(now);
        discard_copies(&files);
        let waiting = self
            .launches
            .iter()
            .any(|l| matches!(l, LaunchIntent::SendFiles(_)));
        if waiting {
            let since = *self.send_files_since.get_or_insert(now);
            if crate::platform::share_too_old(since, now) {
                self.drop_send_files();
            } else {
                let left = since + crate::platform::SIGNED_OUT_SHARE_MS - now;
                next = Some(next.map_or(left, |n| n.min(left)));
            }
        }
        if let Some(ms) = next {
            ctx.request_repaint_after(std::time::Duration::from_millis(ms.unsigned_abs()));
        }
    }

    /// Forgets the files waiting for the "Send to..." picker.
    fn drop_send_files(&mut self) {
        self.send_files_since = None;
        self.launches.retain(|intent| {
            let LaunchIntent::SendFiles(files) = intent else {
                return true;
            };
            discard_copies(files);
            false
        });
    }
}

impl eframe::App for UiApp {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
        self.watch_screens(ctx, frame);
        #[cfg(any(target_arch = "wasm32", target_os = "android"))]
        let _ = frame;
        self.shell_logic(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        match self.lifecycle.surface() {
            Surface::Document => {
                let ctx = ui.ctx().clone();
                self.show_document(&ctx);
            }
            Surface::Root { .. } => {
                // The pass that closed the window to the tray still draws; skip it.
                if self.lifecycle.is_open() {
                    self.draw(ui);
                }
            }
        }
        if !self.lifecycle.is_open() {
            let ctx = ui.ctx().clone();
            self.call_window_from_tray(&ctx);
        }
        self.note_window_frame();
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn on_viewport_open_failed(&mut self, failure: &eframe::ViewportOpenFailure) {
        if failure.viewport_id != document_id() {
            return;
        }
        log::error!(
            "cannot open the window ({:?}): {}",
            failure.stage,
            failure.error
        );
        self.document = None;
        let has_tray = Self::close_to_tray(&mut self.desktop);
        let effects = self.lifecycle.open_failed(has_tray);
        if has_tray {
            log::warn!("zalor stays in the tray; use Show to try again");
        }
        self.pending.extend(effects);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn on_exit(&mut self) {
        self.exit();
    }

    #[cfg(target_arch = "wasm32")]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.exit();
    }
}

impl UiApp {
    /// The shutdown shared by the native and web `on_exit` (whose signatures differ: glow's takes
    /// a context, wgpu's does not).
    fn exit(&mut self) {
        // A last report so a resize made just before the quit is stored.
        self.sync();
        if let Some(desktop) = &mut self.desktop {
            desktop.hooks.exiting();
        }
        let model = self.model.clone();
        let mut core = model.lock();
        // What was shown as deleted goes before the client is told to stop.
        self.gallery_exit(&egui::Context::default(), &mut core);
        // What a conversation window had typed since its last pause.
        self.popouts.close_all(&mut self.conversation, &mut core);
        self.chat_list.settle_undo(&mut core);
        self.catch_up.settle(&mut core);
        if !crate::platform::detaching() {
            core.dispatch(Command::Shutdown);
        }
    }
}

/// A conversation asked for that could not be opened yet.
struct HeldOpen {
    conv: ConvId,
    /// Since when the chat list has been waited on, and the chat that was open then.
    waiting: Option<(i64, Option<ConvId>)>,
}

/// How long a notification's conversation is waited for.
const OPEN_WAIT_MS: i64 = 30_000;

#[cfg(test)]
mod a11y_keys_tests;
#[cfg(test)]
mod a11y_walk_more_tests;
#[cfg(test)]
mod a11y_walk_round4_tests;
#[cfg(test)]
mod a11y_walk_tests;
#[cfg(test)]
mod covered_tests;
#[cfg(test)]
mod idle_lock_tests;
#[cfg(test)]
mod keys_tests;
#[cfg(test)]
mod paste_tests;
#[cfg(test)]
mod search_app_tests;
#[cfg(test)]
mod sends_tests;
#[cfg(test)]
mod tests;
