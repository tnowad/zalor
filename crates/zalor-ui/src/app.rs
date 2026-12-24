//! [`UiApp`]: the eframe app. Draws the shared model, runs intents and drives the window
//! lifecycle (open, close to tray, show, quit).
//!
//! Client events are applied by the model thread ([`crate::ModelThread`]), not here, so nothing
//! depends on frames being drawn. The root viewport's `logic` handles shell requests and reports the
//! status to the desktop hooks on every pass, with or without a window.

use crate::clock::Instant;
use crate::ownerless::{self, Ownerless};
use std::sync::Arc;

use egui::{Color32, Ui, Vec2, ViewportBuilder, ViewportCommand, ViewportId};
use zalor_model::{Command, ConvId, MsgId, Session, State, Timestamp};

use crate::app_prefs::{AppPrefs, ThemeChoice};
use crate::attach::AttachUi;
use crate::backup_ui::BackupStatus;
use crate::banners::{self, BannerAction};
use crate::call_bar::{self, CallAction};
use crate::call_problem;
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
use crate::shell::{Desktop, LaunchIntent, ShellRequest, ShellStatus, SystemAppearance};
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
mod leave;
#[cfg(any(target_arch = "wasm32", test))]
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
    chat_list: ChatList,
    /// A search result's message to scroll to once its conversation has loaded, and when it
    /// was asked for.
    pending_jump: Option<((ConvId, MsgId), Timestamp)>,
    /// The Starred tab ([`Section::Starred`]).
    starred: StarredList,
    /// The Cloud storage page (My Documents).
    my_docs: MyDocs,
    /// The notification center ([`crate::noti_center`]) and whether it replaces the chat list.
    noti: NotiCenter,
    noti_open: bool,
    /// The To-do board ([`Section::Todo`]).
    todo: crate::todo_ui::TodoUi,
    /// The "Auto reply" dialog.
    auto_reply: crate::autoreply_ui::AutoReplyUi,
    /// The Tools menu's dialogs ([`crate::tools_menu`]).
    tools_ui: crate::tools_menu::ToolsUi,
    /// The translation dialog ([`crate::translate_ui`]).
    translate_ui: crate::translate_ui::TranslateUi,
    /// Said once when a click copies text out of an encrypted chat.
    copy_toast: crate::components::toast::Toast,
    /// The maintenance popup ([`crate::maintenance_ui`]).
    maintenance_ui: crate::maintenance_ui::MaintenanceUi,
    conversation: ConversationView,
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
    /// The accent colour the visuals carry now (`None` accent: the default one).
    applied_accent: Option<SystemAppearance>,
    /// The app supplied preferences (or the user changed them): apply them to the process.
    prefs_live: bool,
    applied_language: Option<Lang>,
    /// The Settings pages' own state, and the backup job's status as the app last reported it.
    settings_page: SettingsState,
    backup_status: BackupStatus,
    /// The Data & storage page's job and last scan, as the app last reported them.
    storage_status: crate::StorageStatus,
    /// The "open this file?" question for unusual extensions.
    open_gate: crate::storage_ui::OpenGate,
    stats: FrameStats,
    section: Section,
    dialog: Option<Dialog>,
    /// The expired-session prompt is asking whether to log out.
    expired_logout: bool,
    lifecycle: Lifecycle,
    /// Hands focus to the window with an activation token (Wayland).
    activator: Box<dyn crate::activation::Activator>,
    window: WindowSpec,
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
    last_status: Option<ShellStatus>,
    /// Effects decided outside a pass (a failed window open), applied by the next `logic`.
    pending: Vec<Effect>,
    /// The pictures of a video call.
    video: VideoView,
    /// The "add members" picker of a running group call.
    add_members: AddPicker,
    /// Launch intents (links, files, desktop actions) waiting for a signed-in, drawn window.
    launches: Vec<LaunchIntent>,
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
        Self {
            model,
            login: LoginScreen::default(),
            chat_list: ChatList::default(),
            pending_jump: None,
            starred: StarredList::default(),
            my_docs: MyDocs::default(),
            noti: NotiCenter::default(),
            noti_open: false,
            todo: crate::todo_ui::TodoUi::default(),
            auto_reply: crate::autoreply_ui::AutoReplyUi::default(),
            tools_ui: crate::tools_menu::ToolsUi::default(),
            translate_ui: crate::translate_ui::TranslateUi::default(),
            copy_toast: crate::components::toast::Toast::default(),
            maintenance_ui: crate::maintenance_ui::MaintenanceUi::default(),
            conversation: ConversationView::default(),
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
            vanish: crate::vanish_ui::VanishUi::default(),
            my_profile: crate::my_profile_ui::MyProfileUi::default(),
            lock: crate::app_lock_ui::AppLock::new(&zalor_model::app_lock::LockStore::default()),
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
            applied_accent: None,
            prefs_live: false,
            applied_language: None,
            settings_page: SettingsState::default(),
            backup_status: BackupStatus::default(),
            storage_status: crate::StorageStatus::default(),
            expired_logout: false,
            open_gate: crate::storage_ui::OpenGate::default(),
            stats: FrameStats::from_env(),
            section: Section::default(),
            dialog: None,
            launches: Vec::new(),
            account: None,
            last_account: None,
            ownerless_later: false,
            send_files_since: None,
            held_open: None,
            send_to: None,
            leaving: None,
            gated: None,
            recording_visible: false,
            lifecycle: Lifecycle::new(surface),
            activator: Box::<crate::activation::NativeActivator>::default(),
            window,
            document: None,
            window_state: WindowState::default(),
            reported_window_state: WindowState::default(),
            drawn_since_open: 0,
            window_ready_sent: false,
            settings_asked: false,
            desktop: None,
            started: false,
            last_status: None,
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
        self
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

    /// Puts the app preferences into effect: the theme and the language of the whole process.
    fn apply_app_prefs(&mut self, ctx: &egui::Context) {
        let system = self
            .desktop
            .as_mut()
            .and_then(|d| d.hooks.system_appearance())
            .unwrap_or_default();
        let theme = (self.app_prefs.theme, system.dark);
        if self.applied_theme != Some(theme) {
            self.applied_theme = Some(theme);
            ctx.set_theme(theme.0.preference_with(theme.1));
        }
        if self.applied_accent.map(|a| a.accent) != Some(system.accent) {
            self.applied_accent = Some(system);
            crate::theme::apply_accent(ctx, system.accent);
        }
        let lang = self.app_prefs.effective_language();
        if self.applied_language != Some(lang) {
            self.applied_language = Some(lang);
            crate::i18n::set_language(lang);
            ctx.request_repaint();
        }
    }

    /// Hands changed preferences to the app, and takes changes the app made (the tray menu).
    /// Without desktop hooks nothing is stored or applied: the window keeps its defaults.
    fn sync_app_prefs(&mut self, ctx: &egui::Context) {
        let Some(desktop) = &mut self.desktop else {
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
            self.apply_app_prefs(ctx);
        }
    }

    /// Tells the model whether anyone is looking, and the hooks the status if it changed.
    fn sync(&mut self) {
        let status = {
            let model = self.model.clone();
            let mut core = model.lock();
            core.set_presence(self.lifecycle.visible(), self.lifecycle.focused());
            let now = time_fmt::now().millis();
            let account = core
                .state()
                .account()
                .map(|a| a.user_id.as_str().to_owned());
            self.follow_account_prefs(account.as_deref());
            if account.is_some() {
                self.sync_mutes(&mut core, now);
            }
            crate::sync_suggest::record(core.state(), &mut self.app_prefs);
            let mut status = core.status();
            let (unread, top) = counted_unread(core.state(), &self.app_prefs.mutes, now);
            status.unread = unread;
            status.top_unread = top;
            status.locked = self.lock.is_locked();
            if status.locked {
                status.top_unread = std::sync::Arc::from([]);
            }
            status
        };
        if let Some(desktop) = &mut self.desktop
            && self.last_status.as_ref() != Some(&status)
        {
            desktop.hooks.status_changed(&status);
            self.last_status = Some(status);
        }
        if let Some(desktop) = &mut self.desktop
            && self.reported_prefs != self.prefs
        {
            desktop.hooks.prefs_changed(&self.prefs);
            self.reported_prefs = self.prefs;
        }
        if let Some(desktop) = &mut self.desktop
            && self.reported_window_state != self.window_state
        {
            desktop.hooks.window_state_changed(&self.window_state);
            self.reported_window_state = self.window_state;
        }
    }

    /// Keeps the mutes of the settings and the server's in step. What the user muted or
    /// unmuted since the last pass is sent (`SetMute`); then the server's news is applied: its
    /// whole list at sign-in, or a change another device made. The first list that arrives also
    /// pushes the local mutes it lacks, once ([`AppPrefs::mutes_synced`]).
    fn sync_mutes(&mut self, core: &mut ModelCore, now: i64) {
        use zalor_model::MuteUpdate;
        // 1. The user's decisions.
        if *self.app_prefs.mutes != self.mutes_known {
            let mut commands = Vec::new();
            let known = std::mem::take(&mut self.mutes_known);
            for (conv, until) in self.app_prefs.mutes.active(now) {
                if known.end_of(conv) != Some(*until) {
                    commands.push(core.state().mute_command(
                        &zalor_model::ConvId::new(conv.as_str()),
                        Some(*until),
                        zalor_model::Timestamp(now),
                    ));
                }
            }
            for (conv, _) in known.active(now) {
                if self.app_prefs.mutes.until(conv, now).is_none() {
                    commands.push(core.state().mute_command(
                        &zalor_model::ConvId::new(conv.as_str()),
                        None,
                        zalor_model::Timestamp(now),
                    ));
                }
            }
            self.mutes_known = (*self.app_prefs.mutes).clone();
            core.dispatch_all(commands);
        }
        // 2. The server's news.
        let updates = core.state_mut().take_mute_updates();
        if updates.is_empty() {
            return;
        }
        let mut pushes = Vec::new();
        for update in updates {
            let first = !self.app_prefs.mutes_synced;
            let mutes = Arc::make_mut(&mut self.app_prefs.mutes);
            match update {
                MuteUpdate::Replace(entries) => {
                    if first {
                        // Mutes made before the server list was read: send the ones it lacks.
                        for (conv, until) in mutes.active(now) {
                            if !entries.iter().any(|e| e.conv.as_str() == conv.as_str()) {
                                pushes.push(core.state().mute_command(
                                    &zalor_model::ConvId::new(conv.as_str()),
                                    Some(*until),
                                    zalor_model::Timestamp(now),
                                ));
                            }
                        }
                    } else {
                        *mutes = crate::mute::MuteList::default();
                    }
                    for e in entries {
                        mutes.mute(e.conv.as_str(), e.until_ms);
                    }
                    self.app_prefs.mutes_synced = true;
                }
                MuteUpdate::One { conv, until_ms } => match until_ms {
                    Some(until) => mutes.mute(conv.as_str(), until),
                    None => mutes.unmute(conv.as_str()),
                },
            }
        }
        self.mutes_known = (*self.app_prefs.mutes).clone();
        core.dispatch_all(pushes);
    }

    /// Runs the desktop side on every root pass: requests from the tray, notifications and other
    /// instances, the root window's close, and the status report.
    fn shell_logic(&mut self, ctx: &egui::Context) {
        if !self.started {
            self.started = true;
            if let Some(desktop) = &mut self.desktop {
                desktop.hooks.started();
            }
        }
        // Before the requests too: one of them may show the window again.
        self.release_unseen_mic();
        let mut effects = std::mem::take(&mut self.pending);
        let was_open = self.lifecycle.is_open();

        if let Surface::Root { .. } = self.lifecycle.surface() {
            let (focused, minimized, close_requested) = ctx.input(|i| {
                let viewport = i.viewport();
                // A hidden root window (closed to the tray) has no placement worth keeping.
                if was_open {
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
                }
                (
                    viewport.focused,
                    viewport.minimized,
                    viewport.close_requested(),
                )
            });
            self.lifecycle.observe(focused, minimized);
            if close_requested {
                let desktop = &mut self.desktop;
                effects.extend(
                    self.lifecycle
                        .close_requested(|| Self::close_to_tray(desktop)),
                );
            }
        }
        // Under a windowless root, a root close only comes from our own `Effect::Exit`; it is
        // never cancelled.

        let mut open = None;
        let requests: Vec<_> = self
            .desktop
            .as_ref()
            .map(|d| d.requests.try_iter().collect())
            .unwrap_or_default();
        for request in requests {
            log::debug!("shell request: {request:?}");
            if request == ShellRequest::Quit {
                crate::shell::quit_acknowledged();
            }
            if let ShellRequest::Launch(intent) = &request {
                self.launches.push(intent.clone());
            }
            self.call_request(&request);
            self.conversation_request(&request);
            if request == ShellRequest::LockApp {
                self.lock_with_screen();
            }
            let (more, conv) = self.lifecycle.request(request);
            effects.extend(more);
            open = conv.or(open);
        }
        if let Some(conv) = open {
            self.held_open = Some(HeldOpen {
                conv,
                waiting: None,
            });
        }
        if !self.lock.is_locked() {
            let model = self.model.clone();
            let mut core = model.lock();
            self.answer_pending(&mut core);
            self.open_held(&mut core);
        }
        // Also when only `open` changed: the next full root pass (un)declares the document.
        if !effects.is_empty() || self.lifecycle.is_open() != was_open {
            self.apply_effects(ctx, effects);
        }
        self.release_unseen_mic();
        self.sync();
        self.sync_app_prefs(ctx);
    }

    /// Opens the conversation a notification asked for, once the chat list has it and the hidden
    /// chats are known: within [`OPEN_WAIT_MS`] of the account being there, and not if the user
    /// has opened something else in the meantime.
    fn open_held(&mut self, core: &mut ModelCore) {
        if !matches!(core.state().session(), Session::SignedIn(_)) {
            return;
        }
        let Some(mut held) = self.held_open.take() else {
            return;
        };
        let now = time_fmt::now().millis();
        let active = core.state().active();
        let (since, was_active) = held.waiting.get_or_insert_with(|| (now, active.cloned()));
        if now - *since >= OPEN_WAIT_MS || active != was_active.as_ref() {
            return;
        }
        if !core.state().hidden_settled() || core.state().conversation(&held.conv).is_none() {
            self.held_open = Some(held);
            return;
        }
        // A hidden chat asks for its PIN first.
        let to = Leave::chat(held.conv, None, Some(Section::Messages));
        self.leave(core, to);
    }

    /// The screen locked ([`ShellRequest::LockApp`]): lock if the setting is on and the signed-in
    /// account has a passcode. Never opens the set-passcode dialog.
    fn lock_with_screen(&mut self) {
        if !self.app_prefs.lock_with_screen {
            return;
        }
        let user = self
            .model
            .lock()
            .state()
            .account()
            .map(|a| a.user_id.as_str().to_owned());
        if let Some(user) = user
            && self.lock.lock_now(&user, &self.app_prefs.app_lock)
        {
            log::info!("app lock engaged with the screen lock");
        }
    }

    /// A notification button for a conversation: "Mark as read" and the inline reply. Neither
    /// shows the window.
    fn conversation_request(&self, request: &ShellRequest) {
        // Normally already applied by `ShellSender::send` (no frame needed); this covers a sender
        // without a model attached.
        crate::shell::apply_conversation_request(&self.model, request, self.lock.is_locked());
    }

    /// A notification button for a call: answer or decline it, if it still rings. Behind the app
    /// lock an answer is only noted ([`Self::answer_pending`]); declining works.
    fn call_request(&mut self, request: &ShellRequest) {
        let (id, answer) = match request {
            ShellRequest::AnswerCall { call_id } => (*call_id, true),
            ShellRequest::DeclineCall { call_id } => (*call_id, false),
            _ => return,
        };
        let mut core = self.model.lock();
        if core.state().call().and_then(|c| c.call_id) != Some(id) {
            log::debug!("call {id} no longer rings; ignoring the notification button");
            return;
        }
        if !answer {
            self.pending_accept = None;
            core.call_intent(State::decline_call);
        } else if self.lock.is_locked() {
            self.pending_accept = Some(id);
        } else {
            core.call_intent(State::answer_call);
        }
    }

    /// Answers the call accepted behind the lock, now that the app is unlocked, if it still
    /// rings. Anything else that ended the lock (a sign-out) forgets it.
    fn answer_pending(&mut self, core: &mut ModelCore) {
        let Some(id) = self.pending_accept else {
            return;
        };
        if self.lock.is_locked() {
            return;
        }
        self.pending_accept = None;
        let ringing = core.state().call().is_some_and(|c| c.call_id == Some(id));
        if ringing && matches!(core.state().session(), Session::SignedIn(_)) {
            core.call_intent(State::answer_call);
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
        let builder = self
            .document
            .get_or_insert_with(|| {
                // The saved placement (if any) and the zoom it was saved under.
                self.window
                    .builder(Some(&self.window_state), self.prefs.zoom)
            })
            .clone();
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
        self.lifecycle.observe(Some(focused), minimized);
        if close_requested {
            let desktop = &mut self.desktop;
            let effects = self
                .lifecycle
                .close_requested(|| Self::close_to_tray(desktop));
            self.apply_effects(ui.ctx(), effects);
            self.sync();
            if !self.lifecycle.is_open() {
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
    }

    /// Draws the whole window.
    pub fn draw(&mut self, ui: &mut Ui) {
        let started = Instant::now();
        layout::zoom_keys(ui.ctx());
        let model = self.model.clone();
        let mut core = model.lock();
        let lock_wait = started.elapsed();
        self.follow_account(&core);
        crate::mute::publish(ui.ctx(), &self.app_prefs.mutes);
        crate::mute::publish_exceptions(
            ui.ctx(),
            &self.app_prefs.mute_exceptions,
            self.app_prefs.notify.muted_mentions,
        );
        if self.lock_gate(ui, &mut core) {
            // A question left open behind the lock is not asked again after it.
            self.expired_logout = false;
            drop(core);
            self.end_frame(ui, started, lock_wait);
            return;
        }
        if matches!(core.state().session(), Session::SignedIn(_)) {
            self.open_held(&mut core);
            self.main_screen(ui, &mut core);
        } else {
            self.signed_out_screen(ui, &mut core);
        }
        self.expired_prompt(ui.ctx(), &mut core);
        if let Some(action) = image_viewer::show(ui.ctx(), core.state()) {
            self.viewer_action(action, &mut core);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let commands = self.file_jobs.poll(ui.ctx(), core.state_mut());
            core.dispatch_all(commands);
        }
        #[cfg(not(target_arch = "wasm32"))]
        match crate::video_viewer::show(ui.ctx(), core.state_mut()) {
            Some(crate::video_viewer::VideoAction::Command(command)) => core.dispatch(*command),
            Some(crate::video_viewer::VideoAction::OpenExternally { url, name }) => {
                // A video is named by its sender: the same question as any other file.
                if self.open_gate.allows(&self.app_prefs.files, &url, &name) {
                    let command = core.state_mut().open_file(&url, &name);
                    core.dispatch_all(command);
                }
            }
            None => {}
        }
        if self.contacts.dialog(ui.ctx(), &mut core).is_some() {
            self.section = Section::Messages;
        }
        if matches!(core.state().session(), Session::SignedIn(_)) {
            self.run_launches(ui.ctx(), &mut core);
        }
        discard_copies(&self.attach.sent.take_done(core.state()));
        self.load_account_settings(&mut core);
        let fetches = media::after_frame(ui.ctx(), core.state_mut());
        core.dispatch_all(fetches);
        let fetches = crate::voice::after_frame(ui.ctx(), core.state_mut());
        core.dispatch_all(fetches);
        let fetches = crate::sticker_view::after_frame(ui.ctx(), core.state_mut());
        core.dispatch_all(fetches);
        self.push_chat_prefs(ui.ctx());
        core.state_mut()
            .set_typing_shown(self.app_prefs.show_typing);
        crate::msg_menu::set_double_click_reply(ui.ctx(), self.app_prefs.double_click_reply);
        crate::composer::set_suggest_mentions(ui.ctx(), self.app_prefs.suggest_mentions);
        crate::chat_prefs::set(ui.ctx(), self.app_prefs.chat);
        crate::screenshot_keys::set(ui.ctx(), self.app_prefs.screenshot_keys);
        crate::chat_bg::set(ui.ctx(), self.app_prefs.avatar_background);
        if let Some(mode) = crate::composer::take_sheet_paste(ui.ctx()) {
            self.app_prefs.sheet_paste = mode;
        }
        crate::composer::set_sheet_paste(ui.ctx(), self.app_prefs.sheet_paste);
        let keys = self.media.frame(
            ui.ctx(),
            core.state_mut(),
            self.app_prefs.pause_media_in_calls,
        );
        core.dispatch_all(keys);
        let widgets = crate::widget_card::revision();
        let fetches = crate::widget_card::after_frame(core.state_mut());
        if widgets != crate::widget_card::revision() {
            // A card's layout arrived: the rows with its fallback are measured again.
            ui.ctx().request_repaint();
        }
        core.dispatch_all(fetches);
        if let Some(sheet) = core.state_mut().take_emoji_sheet() {
            crate::emoji_art::install(ui.ctx(), sheet);
        }
        drop(core);
        self.end_frame(ui, started, lock_wait);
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
                .backup_request(crate::BackupRequest::DeleteUnownedHistory);
        }
    }

    /// Over everything once the server has ended the session: log in again, or log out, which
    /// removes the account's files.
    fn expired_prompt(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        if !core.state().session_expired() {
            self.expired_logout = false;
            return;
        }
        match dialogs::session_expired(ctx) {
            Some(dialogs::Expired::LogIn) => {
                if let Some(command) = core.state_mut().log_in_again() {
                    core.dispatch(command);
                }
            }
            Some(dialogs::Expired::LogOut) => self.expired_logout = true,
            None => {}
        }
        if self.expired_logout {
            match crate::app_lock_ui::confirm_logout(ctx, "zalor-expired-logout-confirm") {
                Some(crate::components::dialog::Choice::Confirm) => {
                    self.expired_logout = false;
                    core.dispatch(Command::Logout);
                }
                Some(crate::components::dialog::Choice::Cancel) => self.expired_logout = false,
                None => {}
            }
        }
    }

    /// What is drawn without an account.
    fn signed_out_screen(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        self.dialog = None;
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
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(fill))
            .show(ui, |ui| {
                self.login_screen(ui, core);
            });
    }

    /// When the account signs out, drops what was waiting to be sent from it: a share must not
    /// turn up for whoever signs in next.
    fn follow_account(&mut self, core: &ModelCore) {
        let account = match core.state().session() {
            Session::SignedIn(account) => Some(account.user_id.as_str().to_owned()),
            _ => None,
        };
        if self.account.is_some() && self.account != account {
            discard_copies(&crate::platform::drop_shares());
            self.drop_send_to();
            self.drop_send_files();
            self.held_open = None;
            // The next account must not find it.
            self.conversation.composer_mut().drop_recording();
            self.leaving = None;
            self.gated = None;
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
        self.account = account;
    }

    /// What the views hold in memory is the previous account's: unsent text and recent emoji
    /// in the composer, searches, open forms and lists. Conversation ids repeat across
    /// accounts (a friend or a group of both), so none of it may stay.
    fn forget_previous_account(&mut self) {
        self.conversation = ConversationView::default();
        self.chat_list = ChatList::default();
        self.contacts = ContactsView::default();
        self.info = InfoPanel::default();
        self.starred = StarredList::default();
        self.my_docs = MyDocs::default();
        self.noti = NotiCenter::default();
        self.todo = crate::todo_ui::TodoUi::default();
        self.auto_reply = crate::autoreply_ui::AutoReplyUi::default();
        self.tools_ui = crate::tools_menu::ToolsUi::default();
        self.translate_ui = crate::translate_ui::TranslateUi::default();
        self.copy_toast = crate::components::toast::Toast::default();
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

    /// Follows the session for the app lock; while locked draws the lock screen and returns true:
    /// nothing of the account is drawn then (`_closeActivityWhenLock`).
    fn lock_gate(&mut self, ui: &mut Ui, core: &mut ModelCore) -> bool {
        let time = ui.input(|i| i.time);
        let who = match core.state().session() {
            Session::SignedIn(account) => {
                crate::app_lock_ui::Who::SignedIn(account.user_id.as_str())
            }
            Session::QrLogin(_) => crate::app_lock_ui::Who::LoginScreen,
            Session::SignedOut => crate::app_lock_ui::Who::Unknown,
        };
        self.lock.sync(who, &self.app_prefs.app_lock, time);
        if !self.lock.is_locked() {
            self.answer_pending(core);
            return false;
        }
        self.dialog = None;
        self.lock_screen(ui, core);
        true
    }

    /// The lock screen in place of the window; "Log out" there is the way out of a forgotten
    /// passcode (the original has no other), and drops the passcode with the session.
    fn lock_screen(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        let user = core
            .state()
            .account()
            .map(|a| a.user_id.as_str().to_owned());
        let entry = user
            .as_deref()
            .and_then(|u| self.app_prefs.app_lock.get(u))
            .cloned();
        // A call goes on behind the lock: it can be ended here, without showing with whom.
        if let Some(call) = core.state().call().cloned()
            && let Some(action) = call_bar::locked(
                ui,
                &call,
                time_fmt::now(),
                call.phase == zalor_model::CallPhase::Incoming
                    && call.call_id == self.pending_accept
                    && self.pending_accept.is_some(),
            )
        {
            // The camera a shared screen replaced must not take over when the share stops:
            // turning it on needs an unlock.
            if action == CallAction::ShareScreen(None) && call.camera_on {
                self.call_action(core, CallAction::Camera(false));
            }
            self.call_action(core, action);
        }
        if let Some(crate::app_lock_ui::LockAction::Logout) =
            self.lock.screen(ui, core.state(), entry.as_ref())
        {
            if let Some(user) = &user {
                std::sync::Arc::make_mut(&mut self.app_prefs.app_lock).remove(user);
            }
            core.dispatch(Command::Logout);
        }
    }

    /// What every frame ends with: hands changed preferences on and records the frame's timing.
    fn end_frame(&mut self, ui: &mut Ui, started: Instant, lock_wait: std::time::Duration) {
        if self.app_prefs != self.reported_app_prefs && self.desktop.is_some() {
            // An edit in Settings: show it now, and have the root pass hand it to the app.
            self.prefs_live = true;
            self.apply_app_prefs(ui.ctx());
            ui.ctx().request_repaint_of(ViewportId::ROOT);
        }
        self.prefs.zoom = ui.ctx().zoom_factor();
        self.prefs.info_open = self.info_open;
        self.after_recording_bar(ui.ctx());
        let time = ui.input(|i| i.time);
        self.stats.record(time, started.elapsed(), lock_wait);
        self.stats.show(ui.ctx());
    }

    /// Closes the "Send to..." picker without sending.
    fn drop_send_to(&mut self) {
        if let Some(dialog) = self.send_to.take() {
            discard_copies(dialog.files());
        }
    }

    /// Carries out what other launches asked for (links, files, desktop actions) now that the
    /// account is signed in, and draws the "Send to..." picker.
    fn run_launches(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        // Files that waited too long for this sign-in go nowhere, whether or not a frame was
        // drawn when their time ran out.
        let now = time_fmt::now().millis();
        if self
            .send_files_since
            .take()
            .is_some_and(|since| crate::platform::share_too_old(since, now))
        {
            self.drop_send_files();
        }
        for intent in std::mem::take(&mut self.launches) {
            match intent {
                LaunchIntent::NewMessage => {
                    if self.mode.single_pane() {
                        core.state_mut().close_conversation();
                    }
                    self.focus_search();
                }
                LaunchIntent::FindPhone(phone) => {
                    self.section = Section::Contacts;
                    self.contacts.find_phone(core, &phone);
                }
                LaunchIntent::JoinGroup(link) => {
                    crate::group_admin::request(
                        ctx,
                        crate::group_admin::Request::JoinLink(Some(link)),
                    );
                }
                LaunchIntent::CreateGroup => {
                    self.section = Section::Messages;
                    self.chat_list.open_new_group();
                }
                LaunchIntent::SendFiles(files) => match &mut self.send_to {
                    Some(dialog) => dialog.add_files(files),
                    None => self.send_to = SendToDialog::new(files),
                },
            }
        }
        let (shares, expired) = crate::platform::take_shares(now);
        discard_copies(&expired);
        for share in shares {
            let files = share.files.clone();
            match &mut self.send_to {
                Some(dialog) => dialog.add_share(share),
                None => self.send_to = SendToDialog::shared(share),
            }
            // Past the dialog's limit: nothing will send them.
            discard_copies(&left_out(files, self.send_to.as_ref()));
        }
        let Some(dialog) = &mut self.send_to else {
            return;
        };
        match dialog.show(ctx, core.state()) {
            SendToOutcome::Open => {}
            SendToOutcome::Cancelled => self.drop_send_to(),
            SendToOutcome::Send(targets) => {
                let files = dialog.files().to_vec();
                let text = dialog.text().map(str::to_owned);
                self.send_to = None;
                for conv in &targets {
                    AttachUi::send_paths(core, conv, files.clone(), self.attach.hd_photos());
                    self.attach.sent.add(conv, &files);
                    if let Some(text) = &text {
                        let command = core.state_mut().send_text(conv, text, time_fmt::now());
                        core.dispatch_all(command);
                    }
                }
                if let [conv] = targets.as_slice() {
                    self.section = Section::Messages;
                    let commands = core.state_mut().open_conversation(conv);
                    core.dispatch_all(commands);
                }
            }
        }
    }

    /// The layout of the last drawn frame.
    #[cfg(test)]
    pub(crate) fn mode(&self) -> LayoutMode {
        self.mode
    }

    #[cfg(test)]
    pub(crate) fn contacts_profile_open(&self) -> bool {
        self.contacts.profile_open()
    }

    #[cfg(test)]
    pub(crate) fn section(&self) -> Section {
        self.section
    }

    #[cfg(test)]
    pub(crate) fn settings_prefs(&self) -> &AppPrefs {
        &self.app_prefs
    }

    #[cfg(test)]
    pub(crate) fn translate_ui(&mut self) -> &mut crate::translate_ui::TranslateUi {
        &mut self.translate_ui
    }

    #[cfg(test)]
    pub(crate) fn dialog(&self) -> Option<Dialog> {
        self.dialog
    }

    /// Opens the "Create Poll" dialog for `conv`, as the composer's "more" menu does (snapshot
    /// tests).
    #[cfg(test)]
    pub(crate) fn open_create_poll(&mut self, conv: &ConvId) {
        use crate::group_tools::{Intent, ToolDialog};
        let model = self.model.clone();
        self.tools.handle(
            &mut model.lock(),
            Intent::Open(ToolDialog::create_poll(conv)),
        );
    }

    /// The open "Create Poll" form (snapshot tests fill it in).
    #[cfg(test)]
    pub(crate) fn poll_form_mut(&mut self) -> Option<&mut crate::group_tools::forms::PollForm> {
        match self.tools.dialog_mut() {
            Some(crate::group_tools::ToolDialog::CreatePoll { form, .. }) => Some(form),
            _ => None,
        }
    }

    /// Errors while signed out (a failed login, a stopped client) above the login screen.
    fn signed_out_banners(ui: &mut Ui, core: &mut ModelCore) {
        if core.state().last_error().is_none() && !core.client_gone() {
            return;
        }
        let gone = core.client_gone();
        egui::Panel::top("zalor-login-banners")
            .show_separator_line(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin::same(8)))
            .show(ui, |ui| {
                if banners::show(ui, core.state(), gone) == Some(BannerAction::DismissError) {
                    core.state_mut().dismiss_error();
                }
            });
    }

    fn login_screen(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        match self.login.show(ui, core.state(), time_fmt::now()) {
            Some(LoginAction::StartQr) => {
                let command = core.state_mut().start_qr_login();
                core.dispatch(command);
            }
            Some(LoginAction::OpenPassword) => {
                let commands = core.state_mut().open_password_login();
                core.dispatch_all(commands);
            }
            Some(LoginAction::Password(action)) => {
                use crate::password_ui::PasswordAction;
                let command = match action {
                    PasswordAction::Back => Some(core.state_mut().close_password_login()),
                    PasswordAction::ReloadCaptcha => core.state_mut().reload_captcha(),
                    PasswordAction::Forgot => core.state_mut().open_password_reset(),
                    PasswordAction::Submit(command) => core.state_mut().submit_password(*command),
                };
                core.dispatch_all(command);
            }
            Some(LoginAction::SetLanguage(lang)) => {
                // Stored like the Settings switch; shown now even where nothing is stored.
                self.app_prefs.language = Some(lang);
                crate::i18n::set_language(lang);
            }
            None => {}
        }
    }

    fn banner_action(core: &mut ModelCore, prefs: &mut AppPrefs, action: BannerAction) {
        match action {
            BannerAction::SyncNow => {
                crate::sync_suggest::dismiss(core.state(), prefs);
                if let Some(c) = core.state_mut().start_sync() {
                    core.dispatch(c);
                }
            }
            BannerAction::TurnOnNotifications => {
                prefs.notify.enabled = true;
                prefs.notify.calls = true;
                prefs.notify.groups = true;
            }
            BannerAction::DismissSyncSuggestion => {
                crate::sync_suggest::dismiss(core.state(), prefs);
            }
            BannerAction::Reconnect => core.dispatch(Command::Reconnect),
            BannerAction::DismissError => core.state_mut().dismiss_error(),
            BannerAction::DismissSync => core.state_mut().dismiss_sync(),
            BannerAction::DismissInfo => core.state_mut().dismiss_info(),
            BannerAction::CancelSync => {
                if let Some(c) = core.state_mut().cancel_sync() {
                    core.dispatch(c);
                }
            }
        }
    }

    fn dialog_action(core: &mut ModelCore, action: &DialogAction) {
        let command = match action {
            DialogAction::Logout => Some(Command::Logout),
            DialogAction::StartSync => core.state_mut().start_sync(),
            DialogAction::CancelSync => core.state_mut().cancel_sync(),
            DialogAction::DismissSync => {
                core.state_mut().dismiss_sync();
                None
            }
            // Handled by the caller, which owns the desktop hooks.
            DialogAction::PrivacyLoad => core.state_mut().request_privacy(),
            DialogAction::PrivacyLoadBlocked => {
                Some(Command::Contacts(zalor_model::ContactsCommand::LoadBlocked))
            }
            DialogAction::PrivacySet(key, value) => core.state_mut().set_privacy(*key, *value),
            DialogAction::PrivacyUnblock(user) => core.state_mut().unblock_user(user),
            DialogAction::PrivacyBlock(user) => core.state_mut().block_user(user),
            DialogAction::PrivacyFind(phone) => core.state_mut().find_by_phone(phone),
            DialogAction::Security(zalor_model::SecurityCommand::Load) => {
                core.state_mut().load_security()
            }
            DialogAction::Security(c) => core.state_mut().change_security(c.clone()),
            DialogAction::SecurityDismiss => {
                core.state_mut().dismiss_security();
                None
            }
            DialogAction::SetUserMode(mode) => core.state_mut().set_user_mode(*mode),
            // The profile dialogs were asked for already (`my_profile_ui::request`).
            DialogAction::Backup(_)
            | DialogAction::Storage(_)
            | DialogAction::EditProfile
            | DialogAction::ChangeAvatar => None,
        };
        core.dispatch_all(command);
    }

    /// The incoming-call prompt or the in-call bar, while there is a call; without one, the
    /// "group call in progress" banner of the open group.
    fn call_bar(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        let call = core.state().call().cloned();
        let action = match call.map(|c| call_bar::shown(core.state(), c)) {
            Some(call) => call_bar::show(
                ui,
                core.state(),
                &call,
                time_fmt::now(),
                self.video.preview(),
            ),
            None => {
                call_bar::ongoing(ui, core.state()).or_else(|| call_bar::redial(ui, core.state()))
            }
        };
        if let Some(action) = action {
            if action == CallAction::LeaveVoiceMessage
                && let Some(conv) = core.state().active().cloned()
            {
                crate::composer::request_voice(ui.ctx(), conv);
            }
            self.call_action(core, action);
        }
    }

    fn call_action(&mut self, core: &mut ModelCore, action: CallAction) {
        log::info!("call: {action:?}");
        if action == CallAction::OpenAddMembers {
            if let Some(call) = core.state().call().cloned() {
                self.add_members.open(call.call_id);
                core.call_intent(|state| state.request_group_members(&call.conv));
            }
            return;
        }
        if action == CallAction::Snapshot {
            send_snapshot(core);
            return;
        }
        if action == CallAction::AnswerVoiceOnly {
            core.call_intent(|state| state.set_call_camera(false));
        }
        core.call_intent(|state| match action {
            CallAction::Answer | CallAction::AnswerVoiceOnly => state.answer_call(),
            CallAction::Decline => state.decline_call(),
            CallAction::HangUp => state.hang_up(),
            CallAction::Mute(muted) => state.set_call_muted(muted),
            CallAction::Hold(on) => state.set_call_held(on),
            CallAction::Camera(on) => state.set_call_camera(on),
            CallAction::Join { call_id, video } => state.join_group_call(call_id, video),
            CallAction::ShareScreen(source) => state.share_screen(source),
            CallAction::OpenAddMembers | CallAction::Snapshot => None,
            CallAction::Silence { uid, on } => state.silence_member(uid, on),
            CallAction::CallAgain => state.call_again(),
            CallAction::LeaveVoiceMessage | CallAction::DismissCallAgain => {
                state.dismiss_redial();
                None
            }
        });
    }

    /// The video call's stage over the whole content area. Returns whether it was drawn.
    fn video_stage(&mut self, ui: &mut Ui, core: &mut ModelCore) -> bool {
        let call = core.state().call().cloned();
        self.video.sync(ui.ctx(), call.as_ref(), core.video());
        let Some(call) = call.filter(|c| self.video.takes_window(Some(c))) else {
            return false;
        };
        let call = call_bar::shown(core.state(), call);
        let action = egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                self.video.show(ui, core.state(), &call, time_fmt::now())
            })
            .inner;
        if let Some(action) = action {
            self.call_action(core, action);
        }
        true
    }

    /// What the image viewer's buttons ask for.
    fn viewer_action(&mut self, action: image_viewer::ViewerAction, core: &mut ModelCore) {
        use image_viewer::ViewerAction;
        match action {
            ViewerAction::Save { url, name } => {
                #[cfg(not(target_arch = "wasm32"))]
                let command = if crate::platform::get().is_some() {
                    let to = crate::files::FileAction::SaveToGallery;
                    self.file_jobs.request(core.state_mut(), &url, &name, to)
                } else {
                    core.state_mut().save_file(&url, &name)
                };
                #[cfg(target_arch = "wasm32")]
                let command = core.state_mut().save_file(&url, &name);
                core.dispatch_all(command);
            }
            ViewerAction::Forward { conv, uid } => self.conversation.open_forward(conv, uid),
            ViewerAction::Jump { conv, msg } => {
                self.pending_jump = Some(((conv, msg), time_fmt::now()));
            }
            #[cfg(not(target_arch = "wasm32"))]
            ViewerAction::Copy { url, name } => {
                let command = self.file_jobs.request(
                    core.state_mut(),
                    &url,
                    &name,
                    crate::files::FileAction::CopyImage,
                );
                core.dispatch_all(command);
            }
            #[cfg(not(target_arch = "wasm32"))]
            ViewerAction::ShowInFolder { url, name } => {
                let command = self.file_jobs.request(
                    core.state_mut(),
                    &url,
                    &name,
                    crate::files::FileAction::ShowInFolder,
                );
                core.dispatch_all(command);
            }
            #[cfg(not(target_arch = "wasm32"))]
            ViewerAction::ScanQr { url, name } => {
                let command = self.file_jobs.request(
                    core.state_mut(),
                    &url,
                    &name,
                    crate::files::FileAction::ScanQr,
                );
                core.dispatch_all(command);
            }
            #[cfg(not(target_arch = "wasm32"))]
            ViewerAction::Edit { url, name, conv } => {
                let command = self
                    .file_jobs
                    .request_edit(core.state_mut(), &url, &name, conv);
                core.dispatch_all(command);
            }
            #[cfg(target_arch = "wasm32")]
            ViewerAction::Copy { .. }
            | ViewerAction::ShowInFolder { .. }
            | ViewerAction::ScanQr { .. }
            | ViewerAction::Edit { .. } => {}
        }
    }

    /// Scrolls to the message a search result named, when it has loaded (and gives up when the
    /// user went elsewhere or it takes more than 15 s).
    fn resolve_jump(&mut self, ctx: &egui::Context, state: &State) {
        let Some(((conv, msg), asked)) = &self.pending_jump else {
            return;
        };
        let expired = time_fmt::now().millis() - asked.millis() > 15_000;
        if expired || state.active() != Some(conv) {
            self.pending_jump = None;
        } else if self.conversation.jump_to_message(state, conv, msg) {
            self.pending_jump = None;
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    /// Mutes or unmutes conversations, from the chat list's row menu or the info panel's Mute.
    fn apply_mutes(&mut self, requests: Vec<crate::mute::MuteRequest>) {
        if requests.is_empty() {
            return;
        }
        for request in requests {
            if let Some(exceptions) = request.exceptions {
                Arc::make_mut(&mut self.app_prefs.mute_exceptions).insert(request.conv, exceptions);
                continue;
            }
            let mutes = Arc::make_mut(&mut self.app_prefs.mutes);
            match request.choice {
                Some(choice) => mutes.mute(&request.conv, choice.until(chrono::Local::now())),
                None => mutes.unmute(&request.conv),
            }
        }
    }

    /// Carries out a global keyboard shortcut ([`crate::shortcuts`]).
    fn run_shortcut(&mut self, ctx: &egui::Context, core: &mut ModelCore, action: Action) {
        // Behind a modal dialog only the help and the settings keys are live.
        if self.dialog.is_some()
            && !matches!(
                action,
                Action::ShowShortcuts | Action::OpenSettings | Action::LockApp
            )
        {
            return;
        }
        let leaves = match action {
            Action::FocusSearch => self.mode.single_pane(),
            Action::NextConversation | Action::PreviousConversation | Action::GoTo(_) => true,
            _ => false,
        };
        if leaves && self.asks_before_leaving(Leave::Shortcut(action)) {
            return;
        }
        match action {
            Action::ShowShortcuts => {
                self.dialog = if self.dialog == Some(Dialog::Shortcuts) {
                    None
                } else {
                    Some(Dialog::Shortcuts)
                };
            }
            Action::OpenSettings => self.dialog = Some(Dialog::Settings(Page::default())),
            // Locks at once; without a passcode it opens the dialog to set one.
            Action::LockApp => {
                if let Some(user) = core
                    .state()
                    .account()
                    .map(|a| a.user_id.as_str().to_owned())
                    && !self.lock.lock_now(&user, &self.app_prefs.app_lock)
                {
                    self.lock.open_dialog(&user, &self.app_prefs.app_lock);
                }
            }
            Action::FocusSearch => {
                if self.mode.single_pane() {
                    // The list is the pane that has the search field.
                    core.state_mut().close_conversation();
                }
                self.focus_search();
            }
            Action::NewGroup => {
                self.section = Section::Messages;
                self.chat_list.open_new_group();
            }
            Action::NextConversation | Action::PreviousConversation | Action::GoTo(_) => {
                let step = match action {
                    Action::NextConversation => Some(1),
                    Action::PreviousConversation => Some(-1),
                    _ => None,
                };
                let target = match action {
                    Action::GoTo(n) => self.chat_list.nth(core.state(), usize::from(n)),
                    _ => self.chat_list.neighbour(core.state(), step.unwrap_or(1)),
                };
                if let Some(conv) = target {
                    self.section = Section::Messages;
                    let commands = core.state_mut().open_conversation(&conv);
                    core.dispatch_all(commands);
                    ctx.request_repaint();
                }
            }
            // Consumed where they are handled (zoom, sidebar, the composer, the viewer).
            _ => {}
        }
    }

    #[expect(clippy::too_many_lines, reason = "the screen's sections in one place")]
    fn main_screen(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        self.resolve_jump(ui.ctx(), core.state());
        let p = theme::palette(ui);
        let mode = LayoutMode::for_width(ui.max_rect().width());
        self.mode = mode;
        for action in crate::shortcuts::poll(ui.ctx()) {
            self.run_shortcut(&ui.ctx().clone(), core, action);
        }
        if ui.input_mut(|i| i.consume_shortcut(&layout::SIDEBAR_SHORTCUT)) {
            self.prefs.sidebar_collapsed = !self.prefs.sidebar_collapsed;
        }
        let in_conversation = matches!(self.section, Section::Messages | Section::Starred)
            && core.state().active().is_some();
        let rail_action = if !mode.single_pane() {
            egui::Panel::left("zalor-rail")
                .exact_size(rail::WIDTH)
                .resizable(false)
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(p.rail_bg))
                .show(ui, |ui| {
                    rail::show(ui, core.state(), self.section, self.prefs.sidebar_collapsed)
                })
                .inner
        } else if !in_conversation {
            // Single pane: the rail becomes a bottom bar under the lists; an open
            // conversation has its back button instead.
            egui::Panel::bottom("zalor-nav-bar")
                .exact_size(layout::NAV_BAR_HEIGHT)
                .resizable(false)
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(p.rail_bg))
                .show(ui, |ui| rail::show_bar(ui, core.state(), self.section))
                .inner
        } else {
            None
        };
        match rail_action {
            Some(RailAction::Section(section)) => self.leave(core, Leave::Section(section)),
            Some(RailAction::Account) => self.dialog = Some(Dialog::Account),
            Some(RailAction::Settings) => self.dialog = Some(Dialog::Settings(Page::default())),
            Some(RailAction::Cloud) => {
                let cloud = core
                    .state()
                    .conversations()
                    .find(|c| c.special == zalor_model::SpecialChat::MyCloud)
                    .filter(|c| !core.state().is_hidden(&c.id))
                    .map(|c| c.id.clone());
                if let Some(conv) = cloud {
                    self.leave(core, Leave::chat(conv, None, Some(Section::Messages)));
                }
            }
            Some(RailAction::ToggleSidebar) => {
                self.prefs.sidebar_collapsed = !self.prefs.sidebar_collapsed;
            }
            Some(RailAction::Tool(tool)) => self.open_tool(ui.ctx(), core, tool),
            None => {}
        }
        self.call_bar(ui, core);
        if let Some(problem) = core.state().call_problem()
            && call_problem::show(ui.ctx(), problem)
        {
            core.state_mut().dismiss_call_problem();
        }
        if let Some(users) = self.add_members.show(ui.ctx(), core.state()) {
            core.call_intent(|state| state.invite_to_group_call(&users));
        }
        if !self.video_stage(ui, core) {
            match self.section {
                Section::Messages | Section::Starred | Section::Todo => {
                    self.messages_section(ui, core, mode);
                }
                Section::Contacts => self.contacts_section(ui, core, mode),
                Section::Cloud => self.cloud_section(ui, core),
            }
            if let Some(call) = core
                .state()
                .call()
                .filter(|c| VideoView::staged(c) && c.phase != zalor_model::CallPhase::Incoming)
            {
                let call = call_bar::shown(core.state(), call.clone());
                self.video.show_mini(ui.ctx(), &call, time_fmt::now());
            }
        }
        if self.dialog.is_some()
            && let Some(desktop) = &mut self.desktop
        {
            self.backup_status = desktop.hooks.backup_status();
            self.storage_status = desktop.hooks.storage_status();
        }
        if let Some(desktop) = &mut self.desktop {
            crate::speech_ui::sync(ui.ctx(), desktop.hooks.as_mut());
        }
        if matches!(self.dialog, Some(Dialog::Settings(_))) {
            self.settings_page.ownerless.found = self.ownerless(self.backup_status.unowned_history);
        }
        let mut extra = DialogContext {
            prefs: &mut self.app_prefs,
            backup: &self.backup_status,
            storage: &self.storage_status,
            page: &mut self.settings_page,
        };
        for action in dialogs::show(ui.ctx(), &mut self.dialog, core.state(), &mut extra) {
            if let DialogAction::Backup(request) = action {
                if let Some(desktop) = &mut self.desktop {
                    desktop.hooks.backup_request(request);
                    self.backup_status.busy = true;
                    self.backup_status.outcome = None;
                }
            } else if let DialogAction::Storage(job) = action {
                let account = core
                    .state()
                    .account()
                    .map(|a| a.user_id.as_str().to_owned());
                if let (Some(desktop), Some(account)) = (&mut self.desktop, account) {
                    if job == crate::StorageJob::ClearOtherAccounts {
                        // Out of the settings before the files go, so no save brings them back.
                        self.app_prefs.forget_other_accounts();
                        desktop.hooks.app_prefs_changed(&self.app_prefs);
                        self.reported_app_prefs = self.app_prefs.clone();
                    }
                    desktop
                        .hooks
                        .storage_request(crate::StorageRequest { account, job });
                    self.storage_status.busy = true;
                    self.storage_status.outcome = None;
                }
            } else {
                Self::dialog_action(core, &action);
            }
        }
        match self.settings_page.ownerless.request.take() {
            Some(ownerless::Request::Claim) => self.claim_ownerless(),
            Some(ownerless::Request::Delete) => self.delete_ownerless(),
            None => {}
        }
        self.ask_ownerless(ui.ctx(), core.state());
        if let Some((url, name)) = self.open_gate.show(ui.ctx(), &mut self.app_prefs.files) {
            let command = core.state_mut().open_file(&url, &name);
            core.dispatch_all(command);
        }
        let ctx = ui.ctx().clone();
        self.tools.show(&ctx, core);
        // Before the dialogs that take `zalo.me` links, so a link opened from a scanned code
        // reaches them this frame.
        self.qr_scan.show(&ctx);
        self.admin.show(&ctx, core);
        if let Some((url, name)) = self.admin.take_open_file()
            && self.open_gate.allows(&self.app_prefs.files, &url, &name)
        {
            let command = core.state_mut().open_file(&url, &name);
            core.dispatch_all(command);
        }
        let mutes = self.admin.take_mutes();
        self.apply_mutes(mutes);
        self.invite.show(&ctx, core);
        if let Some(conv) = self.invite.take_copy() {
            self.chat_list.open_copy_group(conv);
        }
        if let Some(user) = self.invite.take_create_with() {
            let name = core.state().display_name(&user).to_owned();
            self.chat_list.open_group_with(user, name);
        }
        match self.card_actions.show(&ctx, core, &mut self.contacts) {
            Some(crate::card_actions::Nav::Messages) => self.section = Section::Messages,
            Some(crate::card_actions::Nav::Contacts) => self.section = Section::Contacts,
            None => {}
        }
        self.catalog_ui.show(&ctx, core);
        self.vanish.show(&ctx, core);
        self.my_profile.show(&ctx, core);
        let user = core
            .state()
            .account()
            .map(|a| a.user_id.as_str().to_owned());
        let time = ctx.input(|i| i.time);
        self.lock
            .show_dialogs(&ctx, user.as_deref(), &mut self.app_prefs.app_lock, time);
        self.todo.dialogs(&ctx, core);
        self.pin_gate(&ctx, core);
        self.auto_reply.show(&ctx, core);
        if let Some(conv) = crate::busy_ui::show(&ctx, core) {
            let commands = core.state_mut().open_conversation(&conv);
            core.dispatch_all(commands);
            self.section = Section::Messages;
        }
        self.tools_ui.show(&ctx, core);
        self.translate_ui.show(&ctx, core, &mut self.app_prefs);
        self.copy_toast.show(&ctx, "e2ee-copy");
        self.maintenance_ui
            .show(&ctx, core.state(), time_fmt::now());
    }

    /// The left column's frame: `list_bg`, an 8 px margin.
    fn list_frame(ui: &Ui) -> egui::Frame {
        egui::Frame::new()
            .fill(theme::palette(ui).list_bg)
            .inner_margin(egui::Margin::symmetric(8, 12))
    }

    fn open_tool(
        &mut self,
        ctx: &egui::Context,
        core: &mut ModelCore,
        tool: crate::tools_menu::Tool,
    ) {
        match tool {
            crate::tools_menu::Tool::QuickMessages => self.tools_ui.open_quick_messages(core),
            crate::tools_menu::Tool::AutoReply => crate::autoreply_ui::request(ctx),
            crate::tools_menu::Tool::Labels => {
                // The label dialog is drawn with the chat list.
                self.section = Section::Messages;
                self.noti_open = false;
                self.chat_list.open_labels();
            }
        }
    }

    /// Banners and the chat list (the left column, or the whole window in narrow mode).
    fn chat_list_pane(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        if self.section == Section::Starred {
            self.starred_pane(ui, core);
            return;
        }
        if self.noti_open {
            self.noti_pane(ui, core);
            return;
        }
        if self.section == Section::Todo {
            self.todo_pane(ui, core);
            return;
        }
        let gone = core.client_gone();
        if let Some(action) = banners::show(ui, core.state(), gone)
            .or_else(|| banners::notifications_off(ui, &self.app_prefs.notify))
            .or_else(|| crate::sync_suggest::show(ui, core.state(), &self.app_prefs))
        {
            Self::banner_action(core, &mut self.app_prefs, action);
        }
        self.chat_list.favorites = self.app_prefs.favorites.clone();
        let picked = self.chat_list.show(ui, core.state());
        let jump = self.chat_list.drive(ui.ctx(), core);
        match picked {
            Some(conv) => {
                let msg = jump.filter(|(c, _)| *c == conv).map(|(_, m)| m);
                let pin_passed = self.chat_list.take_pin_passed();
                let to = Leave::Chat {
                    conv,
                    msg,
                    section: None,
                    pin_passed,
                };
                self.leave(core, to);
            }
            None => {
                if let Some(jump) = jump {
                    self.pending_jump = Some((jump, time_fmt::now()));
                }
            }
        }
        let mutes = self.chat_list.take_mutes();
        self.apply_mutes(mutes);
        self.header_effects(ui, core);
        if let Some(tab) = self.chat_list.take_noti_open() {
            self.noti.open(tab);
            self.noti_open = true;
        }
    }

    /// The notification center, in the chat list's place: a click opens the chat and scrolls to
    /// the message ([`Self::resolve_jump`] waits for it to load).
    fn noti_pane(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        for action in self.noti.show(ui, core.state(), time_fmt::now()) {
            match action {
                NotiAction::Back => self.noti_open = false,
                NotiAction::Jump(conv, msg) => {
                    self.leave(core, Leave::chat(conv, Some(msg), None));
                }
                NotiAction::MarkMentionRead(conv, msg) => {
                    core.state_mut().dismiss_mention(&conv, &msg);
                }
                NotiAction::MarkReactionRead(conv, msg) => {
                    core.state_mut().dismiss_reaction(&conv, &msg);
                }
                NotiAction::Delete(conv, msg) => {
                    // "Delete" removes the message for this account (`deleteMessageAndReconnectChatThread`
                    // with `onlyMe`); the row goes at once, the message when the server confirms.
                    let uid = core
                        .state()
                        .messages(&conv)
                        .and_then(|w| w.by_server_id(&msg))
                        .map(|m| m.uid);
                    core.state_mut().drop_notices_of(&conv, &msg);
                    if let Some(command) =
                        uid.and_then(|uid| core.state_mut().delete_for_me(&conv, uid))
                    {
                        core.dispatch(command);
                    }
                }
            }
        }
    }

    /// The To-do board, in the chat list's place: "Jump to message" opens the task's chat and
    /// scrolls to the message it was made from.
    fn todo_pane(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        if let Some(open) = self.todo.pane(ui, core) {
            let to = Leave::chat(open.conv, open.msg, Some(Section::Messages));
            self.leave(core, to);
        }
    }

    /// The Starred tab's list, in the chat list's place: a click opens the chat and scrolls to
    /// the message ([`Self::resolve_jump`] waits for it to load).
    fn starred_pane(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        for action in self.starred.show(ui, core.state()) {
            match action {
                StarAction::Jump(conv, msg) => {
                    self.leave(core, Leave::chat(conv, Some(msg), None));
                }
                StarAction::Unstar(conv, msg) => {
                    core.state_mut().unstar(&conv, &msg);
                }
            }
        }
    }

    /// What the list header's buttons ask for: the add-friend page, and the new-group dialog.
    fn header_effects(&mut self, ui: &Ui, core: &mut ModelCore) {
        if let Some(conv) = self.chat_list.take_favorite_toggle() {
            let marked = std::sync::Arc::make_mut(&mut self.app_prefs.favorites);
            if !marked.remove(conv.as_str()) {
                marked.insert(conv.as_str().to_owned());
            }
        }
        if let Some(page) = self.chat_list.take_open_settings() {
            self.dialog = Some(Dialog::Settings(page));
        }
        if let Some(phone) = self.chat_list.take_find_phone() {
            self.contacts.find_phone(core, &phone);
            self.section = Section::Contacts;
        }
        if self.chat_list.take_add_friend() {
            self.contacts.open_find();
            self.section = Section::Contacts;
        }
        let group = self.chat_list.new_group_dialog(ui.ctx(), core.state());
        if let Some(phones) = self.chat_list.take_phone_lookup() {
            let find = core.state_mut().find_phones(phones);
            core.dispatch_all(find);
        }
        if let Some(group) = group {
            match core.state_mut().create_group(group) {
                Ok(command) => core.dispatch(command),
                Err(problem) => log::warn!("group not created: {problem}"),
            }
        }
    }

    /// The resizable left column of the medium and wide layouts. Its width is remembered
    /// ([`UiPrefs::chat_list_width`]) once a drag ends.
    fn left_column(&mut self, ui: &mut Ui, id: &str, mode: LayoutMode) -> egui::Panel {
        let range = layout::list_range(mode, ui.max_rect().width());
        egui::Panel::left(id.to_owned())
            .resizable(true)
            .default_size(self.prefs.chat_list_width.clamp(range.min, range.max))
            .size_range(range)
            .frame(Self::list_frame(ui))
    }

    /// Remembers the left column's width, unless the user is still dragging it.
    fn note_column_width(&mut self, ui: &Ui, width: f32) {
        if !ui.input(|i| i.pointer.any_down()) && (width - self.prefs.chat_list_width).abs() >= 1.0
        {
            self.prefs.chat_list_width = width.round();
        }
    }

    fn messages_section(&mut self, ui: &mut Ui, core: &mut ModelCore, mode: LayoutMode) {
        crate::presence::tick(ui.ctx(), core);
        let active = core.state().active().cloned();
        if mode.single_pane() {
            // One pane: the list, or the open conversation with a back button.
            match active {
                None => {
                    egui::CentralPanel::default()
                        .frame(Self::list_frame(ui))
                        .show(ui, |ui| self.chat_list_pane(ui, core));
                }
                Some(conv) => self.conversation_pane(ui, core, &conv, mode),
            }
        } else {
            if self.prefs.sidebar_collapsed {
                // The banners live in the sidebar; without it they go above the conversation.
                let gone = core.client_gone();
                if banners::any(core.state(), gone)
                    || crate::sync_suggest::due(core.state(), &self.app_prefs)
                {
                    egui::Panel::top("zalor-collapsed-banners")
                        .show_separator_line(false)
                        .frame(Self::list_frame(ui))
                        .show(ui, |ui| {
                            if let Some(action) =
                                banners::show(ui, core.state(), gone).or_else(|| {
                                    crate::sync_suggest::show(ui, core.state(), &self.app_prefs)
                                })
                            {
                                Self::banner_action(core, &mut self.app_prefs, action);
                            }
                        });
                }
            } else {
                let width = self
                    .left_column(ui, "zalor-left-column", mode)
                    .show(ui, |ui| self.chat_list_pane(ui, core))
                    .response
                    .rect
                    .width();
                self.note_column_width(ui, width);
            }
            match active {
                None => {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::new().fill(theme::palette(ui).surface))
                        .show(ui, crate::welcome::show);
                }
                Some(conv) => self.conversation_pane(ui, core, &conv, mode),
            }
        }
        if mode.info_docked() || core.state().active().is_none() {
            self.info_drawer = false;
        }
        if self.info_drawer
            && let Some(conv) = core.state().active().cloned()
        {
            let (close, intents) = self.info.drawer(ui.ctx(), core.state(), &conv);
            if close {
                self.info_drawer = false;
            }
            for intent in intents {
                self.tools.handle(core, intent);
            }
        }
        let mutes = self.info.take_mutes();
        self.apply_mutes(mutes);
        if self.info.take_add_members()
            && let Some(conv) = core.state().active().cloned()
        {
            self.conversation.open_add_members(&conv);
            if let Some(c) = core.state_mut().request_group_members(&conv) {
                core.dispatch_all(Some(c));
            }
        }
    }

    /// The open conversation, with the docked info panel in the wide layout.
    #[expect(clippy::too_many_lines, reason = "one arm per conversation action")]
    fn conversation_pane(
        &mut self,
        ui: &mut Ui,
        core: &mut ModelCore,
        conv: &ConvId,
        mode: LayoutMode,
    ) {
        let docked = mode.info_docked() && self.info_open;
        if docked {
            let intents = egui::Panel::right("zalor-info")
                .exact_size(info_panel::WIDTH)
                .resizable(false)
                .frame(egui::Frame::new().fill(theme::palette(ui).surface))
                .show(ui, |ui| self.info.show(ui, core.state(), conv))
                .inner;
            for intent in intents {
                self.tools.handle(core, intent);
            }
        }
        let chrome = Chrome {
            info_open: if mode.info_docked() {
                self.info_open
            } else {
                self.info_drawer
            },
            back: mode.single_pane(),
            compact: mode.single_pane(),
            search_open: false,
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                self.attach.show(ui, core, conv);
                for action in self.conversation.show(ui, core.state(), conv, chrome) {
                    let command = match action {
                        ConversationAction::Composer(out) => {
                            let ctx = ui.ctx().clone();
                            let mut features = crate::composer::Features {
                                ctx: &ctx,
                                attach: &mut self.attach,
                                tools: &mut self.tools,
                            };
                            let now = time_fmt::now();
                            if let Some(notice) =
                                crate::composer::apply(core, conv, *out, now, &mut features)
                            {
                                self.conversation.composer_notice(notice);
                            }
                            None
                        }
                        ConversationAction::Log(LogAction::Seen {
                            mentions,
                            reactions,
                        }) => {
                            let state = core.state_mut();
                            for uid in mentions {
                                let msg = state
                                    .messages(conv)
                                    .and_then(|w| w.by_uid(uid))
                                    .and_then(|m| m.server_id.clone());
                                if let Some(msg) = msg {
                                    state.dismiss_mention(conv, &msg);
                                }
                            }
                            for msg in reactions {
                                state.dismiss_reaction(conv, &msg);
                            }
                            None
                        }
                        ConversationAction::Log(LogAction::LoadOlder) => {
                            core.state_mut().request_older_at(conv, time_fmt::now())
                        }
                        ConversationAction::Log(LogAction::Retry(local_id)) => {
                            core.state_mut().retry_send(conv, local_id)
                        }
                        ConversationAction::Log(LogAction::React { uid, emoji }) => {
                            core.state_mut().react(conv, uid, emoji.as_deref())
                        }
                        ConversationAction::Log(LogAction::SetPinned { uid, pin }) => {
                            if pin && crate::e2ee::copies_text(core.state(), conv, uid) {
                                let now = ui.input(|i| i.time);
                                self.copy_toast.say(crate::i18n::t("e2ee.copy_pin"), now);
                            }
                            core.state_mut().set_pinned(conv, uid, pin)
                        }
                        // Local only: the star is kept in the chat cache, nothing is sent.
                        ConversationAction::Log(LogAction::SetStarred { uid, star }) => {
                            core.state_mut()
                                .set_starred(conv, uid, star, time_fmt::now());
                            None
                        }
                        ConversationAction::Log(LogAction::VoiceToText(url)) => {
                            core.state_mut().request_voice_text(&url)
                        }
                        ConversationAction::Log(LogAction::SaveToMyDocs(uid)) => {
                            if crate::e2ee::copies_text(core.state(), conv, uid) {
                                let now = ui.input(|i| i.time);
                                self.copy_toast.say(crate::i18n::t("e2ee.copy_cloud"), now);
                            }
                            zalor_model::my_docs::cloud_conv(core.state())
                                .and_then(|cloud| core.state_mut().forward(conv, uid, &[cloud], ""))
                        }
                        ConversationAction::Log(LogAction::Translate(uid)) => {
                            self.translate_ui.open(core, conv, uid, &self.app_prefs);
                            None
                        }
                        // The conversation view handles these itself (the "who reacted"
                        // dialog, the composer's reply chip).
                        ConversationAction::Log(
                            LogAction::ShowReactions(_)
                            | LogAction::Reply(_)
                            | LogAction::ReplyToSelection { .. }
                            | LogAction::Details(_)
                            | LogAction::Report(_)
                            | LogAction::Forward(_)
                            | LogAction::DeleteForMe(_)
                            | LogAction::DeleteForAll(_)
                            | LogAction::LoadMembers
                            | LogAction::Recall(_)
                            | LogAction::RecallSelected(_)
                            | LogAction::DeleteSelected(_)
                            | LogAction::ForwardSelected(_)
                            | LogAction::ShowSeen(_)
                            | LogAction::ShowStickerPack(_),
                        ) => None,
                        ConversationAction::Log(LogAction::Remind(uid)) => {
                            if let Some(intent) =
                                crate::msg_menu::reminder_intent(core.state(), conv, uid)
                            {
                                self.tools.handle(core, intent);
                            }
                            None
                        }
                        ConversationAction::Log(LogAction::AssignTask { uid, selected }) => {
                            let message = core.state().messages(conv).and_then(|w| w.by_uid(uid));
                            if let Some(m) = message
                                && let Some(text) =
                                    selected.or_else(|| m.body.text().map(str::to_owned))
                            {
                                let people = crate::msg_menu::mentioned(m);
                                self.todo.open_editor_with(conv.clone(), text, people);
                            }
                            None
                        }
                        ConversationAction::Message(request) => match request {
                            crate::msg_dialogs::MsgRequest::Report { uid, reason, text } => {
                                core.state_mut().report_message(conv, uid, reason, &text)
                            }
                            crate::msg_dialogs::MsgRequest::ReportClosed => {
                                core.state_mut().clear_report();
                                None
                            }
                        },
                        ConversationAction::Forward(request) if request.uids.len() > 1 => core
                            .state_mut()
                            .forward_many(conv, &request.uids, &request.targets, &request.note)
                            .map(|c| c.drop_caption(request.drop_caption)),
                        ConversationAction::Forward(request) => core
                            .state_mut()
                            .forward(conv, request.uid, &request.targets, &request.note)
                            .map(|c| c.drop_caption(request.drop_caption)),
                        ConversationAction::Recall(uids) => {
                            let now = crate::time_fmt::now().millis();
                            match core.state_mut().recall(conv, &uids, now) {
                                Ok(command) => Some(command),
                                Err(refusal) => {
                                    if let Some(text) = crate::multi_actions::refusal_text(refusal)
                                    {
                                        core.state_mut().show_error(text);
                                    }
                                    None
                                }
                            }
                        }
                        ConversationAction::DeleteForAll(uid) => {
                            core.state_mut()
                                .delete_for_all(conv, uid, time_fmt::now().millis())
                        }
                        ConversationAction::DeleteForMe(uid) => {
                            core.state_mut().delete_for_me(conv, uid)
                        }
                        ConversationAction::FindPhones(phones) => {
                            core.state_mut().find_phones(phones)
                        }
                        ConversationAction::AddMembers(users) => {
                            core.state_mut().add_members(conv, &users)
                        }
                        ConversationAction::LoadMembers => {
                            core.state_mut().request_group_members(conv)
                        }
                        ConversationAction::ToggleSearch => {
                            self.conversation.toggle_search();
                            None
                        }
                        ConversationAction::E2eeOffer(accept) => {
                            let command = core.state_mut().answer_e2ee_offer(accept);
                            core.dispatch_all(command);
                            None
                        }
                        ConversationAction::CloseSecurityNotice(off) => {
                            let command = core.state_mut().acknowledge_security(conv, off);
                            core.dispatch_all(command);
                            None
                        }
                        ConversationAction::NewGroup => {
                            self.chat_list.open_new_group();
                            None
                        }
                        ConversationAction::AddMember => {
                            self.conversation.open_add_members(conv);
                            if let Some(c) = core.state_mut().request_group_members(conv) {
                                core.dispatch_all(Some(c));
                            }
                            None
                        }
                        ConversationAction::Log(LogAction::Poll { poll, action }) => {
                            let intent = crate::group_tools::cards::poll_intent(conv, poll, action);
                            self.tools.handle(core, intent);
                            None
                        }
                        ConversationAction::PinToTop(msg) => {
                            core.state_mut().pin_to_top(conv, &msg)
                        }
                        ConversationAction::Unpin(msg) => {
                            core.state_mut().set_pinned_id(conv, &msg, false)
                        }
                        ConversationAction::Log(LogAction::PlayVideo { url, name }) => {
                            // On the web there is no in-app video player; hand the video to the
                            // browser (a new tab), the same as "open file".
                            #[cfg(not(target_arch = "wasm32"))]
                            {
                                let command = crate::video_viewer::open(
                                    ui.ctx(),
                                    core.state_mut(),
                                    &url,
                                    &name,
                                );
                                // Not for a hidden chat: the desktop's media controls
                                // show the name outside the app.
                                if let Some(c) = core
                                    .state()
                                    .conversation(conv)
                                    .filter(|_| !core.state().is_hidden(conv))
                                {
                                    crate::video_viewer::set_artist(&c.name);
                                }
                                command
                            }
                            #[cfg(target_arch = "wasm32")]
                            {
                                core.state_mut().open_file(&url, &name)
                            }
                        }
                        ConversationAction::Log(LogAction::OpenFile { url, name }) => {
                            // Unusual extensions ask first (`storage_ui::OpenGate`).
                            if self.open_gate.allows(&self.app_prefs.files, &url, &name) {
                                core.state_mut().open_file(&url, &name)
                            } else {
                                None
                            }
                        }
                        #[cfg(not(target_arch = "wasm32"))]
                        ConversationAction::Log(LogAction::FileAction { url, name, action }) => {
                            self.file_jobs
                                .request(core.state_mut(), &url, &name, action)
                        }
                        ConversationAction::Log(LogAction::SaveFile { url, name }) => {
                            #[cfg(not(target_arch = "wasm32"))]
                            let command =
                                self.file_jobs
                                    .download_to_folder(core.state_mut(), &url, &name);
                            #[cfg(target_arch = "wasm32")]
                            let command = core.state_mut().save_file(&url, &name);
                            command
                        }
                        ConversationAction::Log(LogAction::CancelDownload { url }) => {
                            core.state_mut().cancel_download(&url)
                        }
                        ConversationAction::Contacts(ContactsAction::Report(chat)) => {
                            self.chat_list.ask_report(&chat, core.state());
                            None
                        }
                        ConversationAction::Contacts(ContactsAction::DeleteChat(chat)) => {
                            self.chat_list.ask_delete(chat);
                            None
                        }
                        ConversationAction::Contacts(action) => {
                            if self.contacts.handle(core, [action]).is_some() {
                                self.section = Section::Messages;
                            }
                            None
                        }
                        ConversationAction::Typing => {
                            core.state_mut().typing_input(conv, time_fmt::now())
                        }
                        ConversationAction::SyncFromPhone => core.state_mut().start_sync(),
                        ConversationAction::Call => core.state_mut().start_call(conv),
                        ConversationAction::VideoCall => core.state_mut().start_video_call(conv),
                        ConversationAction::ToggleInfoPanel => {
                            if mode.info_docked() {
                                self.info_open = !self.info_open;
                            } else {
                                self.info_drawer = !self.info_drawer;
                            }
                            None
                        }
                        ConversationAction::Back => {
                            self.leave(core, Leave::CloseChat);
                            None
                        }
                    };
                    core.dispatch_all(command);
                }
            });
    }

    /// Opens the Cloud storage page: loads the My Cloud history when it is not loaded yet.
    fn enter_cloud(&mut self, core: &mut ModelCore) {
        self.my_docs.enter();
        let state = core.state();
        let Some(conv) = zalor_model::my_docs::cloud_conv(state) else {
            return;
        };
        if state
            .messages(&conv)
            .is_none_or(zalor_model::MessageWindow::is_empty)
        {
            let commands = core.state_mut().open_conversation(&conv);
            core.dispatch_all(commands);
        }
    }

    /// The Cloud storage page, in the whole content area.
    fn cloud_section(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        if self.my_docs.wants_older(core.state())
            && let Some(conv) = zalor_model::my_docs::cloud_conv(core.state())
            && let Some(command) = core.state_mut().request_older(&conv)
        {
            core.dispatch(command);
        }
        let actions = egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(ui, |ui| self.my_docs.show(ui, core.state()))
            .inner;
        let Some(conv) = zalor_model::my_docs::cloud_conv(core.state()) else {
            return;
        };
        for action in actions {
            match action {
                DocsAction::OpenChat(conv) => {
                    self.section = Section::Messages;
                    let commands = core.state_mut().open_conversation(&conv);
                    core.dispatch_all(commands);
                }
                DocsAction::Download(files) => {
                    for (url, name) in files {
                        #[cfg(not(target_arch = "wasm32"))]
                        let command =
                            self.file_jobs
                                .download_to_folder(core.state_mut(), &url, &name);
                        #[cfg(target_arch = "wasm32")]
                        let command = core.state_mut().save_file(&url, &name);
                        if let Some(command) = command {
                            core.dispatch(command);
                        }
                    }
                }
                DocsAction::Jump(conv, msg) => {
                    self.section = Section::Messages;
                    let commands = core.state_mut().open_conversation(&conv);
                    core.dispatch_all(commands);
                    self.pending_jump = Some(((conv, msg), time_fmt::now()));
                }
                DocsAction::Delete(uids) => {
                    for uid in &uids {
                        if let Some(command) = core.state_mut().delete_for_me(&conv, *uid) {
                            core.dispatch(command);
                        }
                    }
                    self.my_docs.forget(&uids);
                }
            }
        }
    }

    fn contacts_section(&mut self, ui: &mut Ui, core: &mut ModelCore, mode: LayoutMode) {
        // Without the nav column (narrow windows, a folded sidebar) its entries sit above the page.
        let column = !mode.single_pane() && !self.prefs.sidebar_collapsed;
        if !column {
            let fill = crate::theme::palette(ui).surface;
            egui::Panel::top("zalor-contacts-tabs")
                .frame(egui::Frame::new().fill(fill).inner_margin(6))
                .show(ui, |ui| self.contacts.tabs(ui, core.state()));
        }
        if column {
            let panel = self.left_column(ui, "zalor-left-column", mode);
            let width = panel
                .show(ui, |ui| {
                    // The list's header stays above the navigation, as in Zalo PC.
                    self.chat_list.contacts_header(ui);
                    ui.add_space(NAV_GAP);
                    self.contacts.nav(ui, core.state());
                })
                .response
                .rect
                .width();
            self.note_column_width(ui, width);
            self.header_effects(ui, core);
            if self.chat_list.has_search() {
                // Typing in the header searches the chats.
                self.section = Section::Messages;
            }
        }
        let actions = egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(ui, |ui| self.contacts.show(ui, core.state()))
            .inner;
        if self.contacts.handle(core, actions).is_some() {
            self.section = Section::Messages;
            if let Some((conv, text)) = self.contacts.take_wish() {
                crate::composer::request_prefill(ui.ctx(), conv, text);
            }
        }
    }
}

impl eframe::App for UiApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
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
        self.model.lock().dispatch(Command::Shutdown);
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

/// The `files` the "Send to..." picker did not take.
fn left_out(
    mut files: Vec<std::path::PathBuf>,
    dialog: Option<&SendToDialog>,
) -> Vec<std::path::PathBuf> {
    files.retain(|f| !dialog.is_some_and(|d| d.files().contains(f)));
    files
}

/// Deletes the private copies among `files`, where the platform makes any.
fn discard_copies(files: &[std::path::PathBuf]) {
    if !files.is_empty()
        && let Some(platform) = crate::platform::get()
    {
        platform.discard(files);
    }
}

/// The unread count the tray and the launcher badge show, and the most recent conversations
/// behind it. Muted conversations are left out (docs/settings.md) unless they hold a mention.
fn counted_unread(
    state: &State,
    mutes: &crate::mute::MuteList,
    now_ms: i64,
) -> (u32, std::sync::Arc<[crate::UnreadConv]>) {
    counted_unread_with(state, mutes, now_ms, |conv| state.has_mention(conv))
}

fn counted_unread_with(
    state: &State,
    mutes: &crate::mute::MuteList,
    now_ms: i64,
    has_mention: impl Fn(&ConvId) -> bool,
) -> (u32, std::sync::Arc<[crate::UnreadConv]>) {
    let mut total = 0u32;
    let mut convs = Vec::new();
    // A hidden chat is neither counted nor named.
    for c in state.conversations().filter(|c| !state.is_hidden(&c.id)) {
        if c.unread == 0 && !c.marked_unread {
            continue;
        }
        if mutes.is_muted(c.id.as_str(), now_ms) && !has_mention(&c.id) {
            continue;
        }
        total = total.saturating_add(c.unread);
        if c.unread > 0 {
            convs.push((
                c.last_activity,
                crate::UnreadConv {
                    conv: c.id.clone(),
                    name: c.name.clone(),
                    count: c.unread,
                },
            ));
        }
    }
    convs.sort_by_key(|c| std::cmp::Reverse(c.0));
    (
        total,
        convs
            .into_iter()
            .map(|(_, c)| c)
            .take(TRAY_UNREAD_LIST)
            .collect(),
    )
}

/// How many unread conversations the tray menu lists.
const TRAY_UNREAD_LIST: usize = 5;

/// Sends the peer's current video picture to the call's chat as a photo.
fn send_snapshot(core: &mut ModelCore) {
    let Some(conv) = core.state().call().map(|c| c.conv.clone()) else {
        return;
    };
    let Some(picture) = core.video().latest(zalor_model::VideoSource::Remote).1 else {
        return;
    };
    let size = [picture.width as usize, picture.height as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, &picture.rgba);
    let (png, dims) = match crate::attach::pick::color_image_png(&image) {
        Ok(x) => x,
        Err(e) => {
            log::warn!("call: cannot encode the snapshot: {e}");
            return;
        }
    };
    let photo = crate::attach::pick::photo_from_png("call-snapshot.png", png, dims);
    let command = core
        .state_mut()
        .send_photos(&conv, vec![photo], false, crate::time_fmt::now());
    core.dispatch_all(command);
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::mpsc;

    use zalor_model::{
        Account, ClientEvent, ConvId, Conversation, ConversationKind, IncomingMessage, MessageBody,
        MsgId, Timestamp, UserId,
    };

    use super::*;
    use crate::model::ModelOptions;
    use crate::shell::{DesktopHooks, ShellRequest, ShellSender, shell_channel};
    use crate::wiring::{EventSink, Waker, event_channel};

    pub(super) struct Rig {
        pub(super) app: UiApp,
        pub(super) events: EventSink,
        rx: mpsc::Receiver<ClientEvent>,
        pub(super) commands: mpsc::Receiver<Command>,
    }

    impl Rig {
        pub(super) fn new() -> Self {
            let (cmd_tx, commands) = mpsc::channel();
            let model = SharedModel::new(Box::new(cmd_tx), &ModelOptions::default());
            let (events, rx) = event_channel();
            Self {
                app: UiApp::new(model),
                events,
                rx,
                commands,
            }
        }

        /// What the model thread does, on this thread.
        pub(super) fn pump(&self) {
            self.app.model().pump(&self.rx, &mut Vec::new());
        }

        pub(super) fn signed_in(&self) {
            self.events.send(ClientEvent::LoggedIn(Account {
                user_id: UserId::new("me"),
                display_name: "Tôi".into(),
                phone: None,
                avatar_url: None,
            }));
        }
    }

    /// Runs frames of a [`UiApp`]'s window content without a window or GPU.
    struct Headless {
        ctx: egui::Context,
        time: f64,
    }

    impl Headless {
        fn new() -> Self {
            let ctx = egui::Context::default();
            crate::fonts::install(&ctx);
            Self { ctx, time: 0.0 }
        }

        fn frame(&mut self, rig: &mut Rig, events: Vec<egui::Event>) {
            rig.pump();
            self.time += 0.05;
            let input = egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 700.0),
                )),
                time: Some(self.time),
                ..Default::default()
            };
            let mut output = self.ctx.run_ui(input, |ui| rig.app.draw(ui));
            // No renderer here; the fork asserts that texture deltas are consumed.
            output.textures_delta.clear();
        }

        /// The texts of one more frame, with the middle of each.
        fn painted(&mut self, rig: &mut Rig) -> std::collections::HashMap<String, egui::Pos2> {
            fn walk(shape: &egui::Shape, out: &mut std::collections::HashMap<String, egui::Pos2>) {
                match shape {
                    egui::Shape::Text(t) => {
                        let rect = t.galley.rect.translate(t.pos.to_vec2());
                        out.insert(t.galley.text().to_owned(), rect.center());
                    }
                    egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
                    _ => {}
                }
            }
            rig.pump();
            self.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 700.0),
                )),
                time: Some(self.time),
                ..Default::default()
            };
            let mut output = self.ctx.run_ui(input, |ui| rig.app.draw(ui));
            output.textures_delta.clear();
            let mut out = std::collections::HashMap::new();
            for clipped in &output.shapes {
                walk(&clipped.shape, &mut out);
            }
            out
        }

        fn click(&mut self, rig: &mut Rig, pos: egui::Pos2) {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(rig, vec![egui::Event::PointerMoved(pos), button(true)]);
            self.frame(rig, vec![button(false)]);
        }
    }

    /// Back on the lock screen leaves the app; what is behind the lock stays as it was.
    #[test]
    fn back_reaches_nothing_behind_the_lock() {
        use zalor_model::app_lock::{LockEntry, LockStore};
        let mut rig = Rig::new();
        rig.signed_in();
        rig.events
            .send(ClientEvent::ConversationsLoaded(vec![conv("a", 1)]));
        rig.pump();
        let a = ConvId::new("a");
        rig.app.model().lock().state_mut().open_conversation(&a);
        rig.app.section = Section::Contacts;
        rig.app.info_drawer = true;
        let mut store = LockStore::default();
        store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
        assert!(rig.app.lock.lock_now("me", &store));
        let ctx = egui::Context::default();
        assert_eq!(rig.app.back_depth(&ctx), 0);
        assert_eq!(rig.app.back(&ctx), Back::Leave);
        assert_eq!(rig.app.section, Section::Contacts);
        assert!(rig.app.info_drawer);
        assert_eq!(rig.app.model().lock().state().active(), Some(&a));
    }

    fn older_pages(commands: &mpsc::Receiver<Command>) -> Vec<Command> {
        commands
            .try_iter()
            .filter(|c| {
                matches!(
                    c,
                    Command::LoadHistory {
                        before: Some(_),
                        ..
                    }
                )
            })
            .collect()
    }

    #[test]
    fn login_screens_draw_headless() {
        use zalor_model::QrImage;

        let mut h = Headless::new();
        let mut rig = Rig::new();
        assert_eq!(rig.commands.try_recv(), Ok(Command::StartQrLogin));
        h.frame(&mut rig, Vec::new());
        rig.events.send(ClientEvent::QrReady {
            image: QrImage::Modules {
                size: 21,
                dark: (0..21 * 21).map(|i| i % 3 == 0).collect(),
            },
            expires_at: Some(Timestamp(i64::MAX / 2)),
        });
        h.frame(&mut rig, Vec::new());
        rig.events.send(ClientEvent::QrScanned {
            display_name: "Lan".into(),
            avatar_url: None,
        });
        h.frame(&mut rig, Vec::new());
        rig.events.send(ClientEvent::QrExpired);
        h.frame(&mut rig, Vec::new());
        rig.signed_in();
        h.frame(&mut rig, Vec::new());
        assert!(rig.app.model().lock().state().account().is_some());
        // The account settings are asked for after the chat list.
        assert_eq!(
            rig.commands
                .try_iter()
                .filter(|c| !matches!(c, Command::Privacy(_)))
                .last(),
            Some(Command::LoadConversations)
        );
    }

    /// The login screen's language links are stored in the app preferences like the Settings
    /// switch (English is already the process language, so the click changes nothing else).
    #[test]
    fn login_language_link_is_stored_in_the_preferences() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut rig = Rig::new();
        assert_eq!(rig.app.app_prefs.language, None);
        // The first pass lays the stack out; the second centres it.
        frame_shapes(&ctx, &mut rig, time, Vec::new());
        click(&ctx, &mut rig, &mut time, "English");
        assert_eq!(rig.app.app_prefs.language, Some(Lang::En));
    }

    /// An expired session draws its prompt over the chats; "Log in" (what its button does)
    /// leads to the QR screen.
    #[test]
    fn expired_session_prompt_draws_headless() {
        let mut h = Headless::new();
        let mut rig = Rig::new();
        rig.signed_in();
        h.frame(&mut rig, Vec::new());
        rig.events.send(ClientEvent::SessionExpired);
        h.frame(&mut rig, Vec::new());
        h.frame(&mut rig, Vec::new());
        assert!(rig.app.model().lock().state().session_expired());
        // The button's effect.
        let command = rig.app.model().lock().state_mut().log_in_again();
        assert_eq!(command, Some(Command::LogInAgain));
        h.frame(&mut rig, Vec::new());
        assert!(matches!(
            rig.app.model().lock().state().session(),
            Session::QrLogin(_)
        ));
    }

    /// "Log out" on the prompt asks first; Back (an Escape) and "No" close the
    /// question only, and "Logout" signs out. With a mouse, and with a finger on a small phone.
    #[test]
    fn expired_session_prompt_logs_out_after_asking() {
        use crate::i18n::t;
        for (size, touch) in [
            (egui::vec2(320.0, 568.0), true),
            (egui::vec2(1000.0, 700.0), false),
        ] {
            let ctx = egui::Context::default();
            crate::fonts::install(&ctx);
            crate::theme::apply(&ctx);
            if touch {
                crate::input_mode::set(&ctx, crate::input_mode::InputMode::Touch);
            }
            let mut rig = Rig::new();
            let mut time = 0.0;
            let mut frame = |rig: &mut Rig, events: Vec<egui::Event>| {
                rig.pump();
                time += 0.05;
                let input = egui::RawInput {
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    time: Some(time),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| rig.app.draw(ui));
                output.textures_delta.clear();
                output.shapes
            };
            // Presses the button painted as `label`, which must be on the screen.
            let mut press = |rig: &mut Rig, label: &str| {
                frame(rig, Vec::new());
                let shapes = frame(rig, Vec::new());
                let at = text_center(&shapes, label)
                    .unwrap_or_else(|| panic!("{label:?}: {:?}", painted_texts(&shapes)));
                assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, size).contains(at));
                let button = |pressed| egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                frame(rig, vec![egui::Event::PointerMoved(at), button(true)]);
                frame(rig, vec![button(false)]);
                frame(rig, Vec::new())
            };
            rig.signed_in();
            rig.events.send(ClientEvent::SessionExpired);
            rig.pump();
            while rig.commands.try_recv().is_ok() {}

            press(&mut rig, t("account.log_out"));
            assert!(rig.app.expired_logout, "asked");
            assert_eq!(rig.app.back(&ctx), Back::Escape);
            press(&mut rig, t("applock.logout_no"));
            assert!(!rig.app.expired_logout);

            // The prompt and the question over it take a Back each.
            press(&mut rig, t("account.log_out"));
            assert_eq!(rig.app.back_depth(&ctx), 2);
            let mut time = 100.0;
            frame_shapes(&ctx, &mut rig, time, vec![crate::app::escape_key(true)]);
            time += 0.05;
            frame_shapes(&ctx, &mut rig, time, Vec::new());
            assert!(!rig.app.expired_logout, "Back closes the question");
            assert_eq!(rig.app.back_depth(&ctx), 1);
            assert!(rig.app.model().lock().state().session_expired());
            assert!(rig.commands.try_iter().all(|c| c != Command::Logout));
        }
    }

    /// The confirmation's "Logout" sends the command that removes the account's files.
    #[test]
    fn expired_session_prompt_confirmed_sends_logout() {
        use crate::i18n::t;
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut rig = Rig::new();
        rig.signed_in();
        rig.events.send(ClientEvent::SessionExpired);
        rig.pump();
        while rig.commands.try_recv().is_ok() {}
        let mut time = 0.0;
        frame_shapes(&ctx, &mut rig, time, Vec::new());
        click(&ctx, &mut rig, &mut time, t("account.log_out"));
        frame_shapes(&ctx, &mut rig, time, Vec::new());
        click(&ctx, &mut rig, &mut time, t("applock.logout_yes"));
        assert!(rig.commands.try_iter().any(|c| c == Command::Logout));
        assert!(!rig.app.expired_logout);
    }

    /// Draws the chat list and a long conversation, then scrolls the log to the top.
    #[test]
    fn message_log_pages_on_scroll_to_top() {
        let mut h = Headless::new();
        let mut rig = Rig::new();
        rig.signed_in();
        let conv = ConvId::new("g");
        rig.events
            .send(ClientEvent::ConversationsLoaded(vec![Conversation::new(
                conv.clone(),
                ConversationKind::Group { member_count: 3 },
                "Nhóm Gia Đình",
            )]));
        h.frame(&mut rig, Vec::new());
        assert!(
            !rig.app
                .model()
                .lock()
                .state_mut()
                .open_conversation(&conv)
                .is_empty()
        );
        rig.events.send(ClientEvent::HistoryLoaded {
            conv: conv.clone(),
            messages: (0..200)
                .map(|i| IncomingMessage {
                    server_id: MsgId::new(format!("m{i}")),
                    local_id: None,
                    sender: UserId::new(if i % 2 == 0 { "me" } else { "lan" }),
                    ts: Timestamp(1_700_000_000_000 + i * 600_000),
                    body: MessageBody::Text(format!("Tiếng Việt ổ ạ ữ #{i}")),
                    reactions: zalor_model::Reactions::default(),
                })
                .collect(),
            has_older: true,
        });
        for _ in 0..5 {
            h.frame(&mut rig, Vec::new());
        }
        // The log starts pinned to the bottom, so it does not page older history on its own.
        assert_eq!(older_pages(&rig.commands), []);

        let wheel_up = || {
            vec![
                egui::Event::PointerMoved(egui::pos2(650.0, 350.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, 100_000.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        for _ in 0..10 {
            h.frame(&mut rig, wheel_up());
        }
        // One page, even though the view stays at the top for several frames.
        assert_eq!(
            older_pages(&rig.commands),
            [Command::LoadHistory {
                conv: conv.clone(),
                before: Some(MsgId::new("m0")),
                limit: zalor_model::HISTORY_PAGE,
            }]
        );

        assert!(
            rig.app
                .model()
                .lock()
                .state_mut()
                .send_text(&conv, "xin chào", Timestamp(1_800_000_000_000))
                .is_some()
        );
        h.frame(&mut rig, Vec::new());
    }

    /// Texts of the galleys painted in `shapes` (recursively).
    fn painted_texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for s in shapes {
            walk(&s.shape, &mut out);
        }
        out
    }

    /// The To-do section paints its tabs and the tasks, and a `chat.todo` line is a card.
    /// Syncs `task`, and with it a copy from a hidden chat, which the board neither lists nor
    /// counts.
    fn send_tasks(rig: &Rig, task: &zalor_model::Task) {
        let secret = zalor_model::Task {
            id: "8".into(),
            content: "Việc kín".into(),
            conv: Some(ConvId::new("g:hidden")),
            ..task.clone()
        };
        let hidden = vec![ConvId::new("g:hidden")];
        rig.events
            .send(ClientEvent::List(zalor_model::ListEvent::HiddenSet(hidden)));
        rig.events
            .send(ClientEvent::Todo(zalor_model::TodoEvent::Synced {
                tasks: vec![task.clone(), secret],
                deleted: vec![],
            }));
    }

    #[test]
    fn todo_section_and_task_card_are_painted() {
        use zalor_model::{Assignee, Task, TaskCard, TodoStatus};
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut rig = Rig::new();
        rig.signed_in();
        let conv = ConvId::new("g:1");
        rig.events
            .send(ClientEvent::ConversationsLoaded(vec![Conversation::new(
                conv.clone(),
                ConversationKind::Group { member_count: 3 },
                "Nhóm",
            )]));
        let task = Task {
            id: "7".into(),
            creator: UserId::new("lan"),
            assignees: vec![Assignee {
                user: UserId::new("me"),
                status: TodoStatus::Waiting,
            }],
            content: "Gửi báo cáo tuần".into(),
            conv: Some(conv.clone()),
            ..Task::default()
        };
        send_tasks(&rig, &task);
        rig.pump();
        rig.app.section = Section::Todo;
        let frames = |rig: &mut Rig, from: i32| {
            let mut texts = Vec::new();
            for i in from..from + 4 {
                rig.pump();
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 700.0),
                    )),
                    time: Some(f64::from(i) * 0.05),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| rig.app.draw(ui));
                output.textures_delta.clear();
                texts = painted_texts(&output.shapes);
            }
            texts
        };
        let texts = frames(&mut rig, 0);
        for want in [
            "To-Do",
            "Assigned",
            "Received",
            "Follow",
            "Doing: 1",
            "Gửi báo cáo tuần",
        ] {
            assert!(
                texts.iter().any(|t| t == want),
                "{want:?} not painted; painted: {texts:?}"
            );
        }
        // The board asked the service for its tasks once.
        let loads = rig
            .commands
            .try_iter()
            .filter(|c| matches!(c, Command::Todo(zalor_model::TodoCommand::Load)))
            .count();
        assert_eq!(loads, 0, "the board was already loaded");
        // A line about the task in its chat is a card.
        rig.app.section = Section::Messages;
        rig.app.model().lock().state_mut().open_conversation(&conv);
        rig.events.send(ClientEvent::MessageReceived {
            conv,
            message: IncomingMessage {
                server_id: MsgId::new("9"),
                local_id: None,
                sender: UserId::new("lan"),
                ts: Timestamp(1_700_000_100_000),
                body: MessageBody::Task(Box::new(TaskCard {
                    action: "todo.create".into(),
                    task,
                    names: vec!["Tôi".into()],
                })),
                reactions: zalor_model::Reactions::default(),
            },
        });
        let texts = frames(&mut rig, 10);
        for want in ["Gửi báo cáo tuần", "Task assigned"] {
            assert!(
                texts.iter().any(|t| t == want),
                "{want:?} not painted; painted: {texts:?}"
            );
        }
    }

    /// A short conversation (history plus a live message) is painted, text included.
    #[test]
    fn open_conversation_paints_its_messages() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut rig = Rig::new();
        rig.signed_in();
        let conv = ConvId::new("g:1");
        rig.events
            .send(ClientEvent::ConversationsLoaded(vec![Conversation::new(
                conv.clone(),
                ConversationKind::Group { member_count: 3 },
                "Nhóm",
            )]));
        rig.pump();
        let open = rig.app.model().lock().state_mut().open_conversation(&conv);
        assert!(!open.is_empty());
        let msg = |id: &str, text: &str, ts: i64| IncomingMessage {
            server_id: MsgId::new(id),
            local_id: None,
            sender: UserId::new("lan"),
            ts: Timestamp(ts),
            body: MessageBody::Text(text.into()),
            reactions: zalor_model::Reactions::default(),
        };
        rig.events.send(ClientEvent::HistoryLoaded {
            conv: conv.clone(),
            messages: vec![msg("1", "lịch sử một", 1_700_000_000_000)],
            has_older: false,
        });
        rig.events.send(ClientEvent::MessageReceived {
            conv: conv.clone(),
            message: msg("2", "tin mới hai", 1_700_000_100_000),
        });
        let mut texts = Vec::new();
        for i in 0..4 {
            rig.pump();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 700.0),
                )),
                time: Some(f64::from(i) * 0.05),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| rig.app.draw(ui));
            output.textures_delta.clear();
            texts = painted_texts(&output.shapes);
        }
        for want in ["lịch sử một", "tin mới hai"] {
            assert!(
                texts.iter().any(|t| t == want),
                "{want:?} not painted; painted: {texts:?}"
            );
        }
    }

    #[derive(Default)]
    struct Recorded {
        statuses: Vec<ShellStatus>,
        started: u32,
        exiting: u32,
    }

    struct Record {
        seen: Rc<RefCell<Recorded>>,
        close_to_tray: bool,
    }

    impl DesktopHooks for Record {
        fn started(&mut self) {
            self.seen.borrow_mut().started += 1;
        }
        fn status_changed(&mut self, status: &ShellStatus) {
            self.seen.borrow_mut().statuses.push(status.clone());
        }
        fn close_to_tray(&mut self) -> bool {
            self.close_to_tray
        }
        fn exiting(&mut self) {
            self.seen.borrow_mut().exiting += 1;
        }
    }

    fn with_desktop(rig: Rig) -> (Rig, ShellSender, Rc<RefCell<Recorded>>) {
        let seen = Rc::new(RefCell::new(Recorded::default()));
        let (shell, requests) = shell_channel(&Waker::new());
        let Rig {
            app,
            events,
            rx,
            commands,
        } = rig;
        let app = app.with_desktop(Desktop {
            hooks: Box::new(Record {
                seen: seen.clone(),
                close_to_tray: true,
            }),
            requests,
        });
        (
            Rig {
                app,
                events,
                rx,
                commands,
            },
            shell,
            seen,
        )
    }

    fn conv(id: &str, unread: u32) -> Conversation {
        let mut c = Conversation::new(
            ConvId::new(id),
            ConversationKind::Direct {
                peer: UserId::new(id),
            },
            id,
        );
        c.unread = unread;
        c
    }

    /// The tray count and list leave muted conversations out unless they hold a mention, list at
    /// most five, and put the most recently active first.
    #[test]
    fn the_unread_count_skips_muted_conversations_without_a_mention() {
        let h = Headless::new();
        let mut rig = Rig::new();
        rig.signed_in();
        let convs = ["a", "b", "c", "d", "e", "f", "g"]
            .into_iter()
            .zip(1u32..)
            .map(|(id, n)| {
                let mut c = conv(id, n);
                c.last_activity = Timestamp::from_millis(i64::from(n) * 1000);
                c
            })
            .collect();
        rig.events.send(ClientEvent::ConversationsLoaded(convs));
        rig.pump();
        rig.app.shell_logic(&h.ctx);
        let model = rig.app.model.clone();
        let mut core = model.lock();
        let mut mutes = crate::mute::MuteList::default();
        mutes.mute("b", crate::mute::FOREVER);
        mutes.mute("g", crate::mute::FOREVER);
        mutes.mute("a", 5); // ended long ago
        // 1+..+7 = 28; "b" (2) and "g" (7) are muted.
        let (count, top) = counted_unread_with(core.state(), &mutes, 1_000, |_| false);
        assert_eq!(count, 28 - 2 - 7);
        let names: Vec<_> = top.iter().map(|u| (u.conv.as_str(), u.count)).collect();
        assert_eq!(names, [("f", 6), ("e", 5), ("d", 4), ("c", 3), ("a", 1)]);
        // A mention in the muted group "g" counts it again.
        let (count, top) = counted_unread_with(core.state(), &mutes, 1_000, |c| c.as_str() == "g");
        assert_eq!(count, 28 - 2);
        assert_eq!(top[0].conv.as_str(), "g");
        // A hidden chat is neither counted nor named.
        core.state_mut().apply(zalor_model::ClientEvent::List(
            zalor_model::ListEvent::HiddenSet(vec![ConvId::new("f")]),
        ));
        let (count, top) = counted_unread_with(core.state(), &mutes, 1_000, |_| false);
        assert_eq!(count, 28 - 2 - 7 - 6);
        assert!(top.iter().all(|u| u.conv.as_str() != "f"));
    }

    fn last_status(seen: &Rc<RefCell<Recorded>>) -> ShellStatus {
        seen.borrow().statuses.last().cloned().unwrap()
    }

    /// Launch intents wait for the sign-in, then open the page, dialog or picker they name.
    #[test]
    fn launch_intents_wait_for_sign_in_and_then_run() {
        let mut h = Headless::new();
        let (mut rig, shell, _seen) = with_desktop(Rig::new());
        let dir = std::env::temp_dir().join(format!("zalor-launch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, b"x").unwrap();

        assert!(shell.send(ShellRequest::Launch(LaunchIntent::FindPhone(
            "0912345678".into()
        ))));
        assert!(shell.send(ShellRequest::Launch(LaunchIntent::SendFiles(vec![file]))));
        assert!(shell.send(ShellRequest::Raise));
        rig.app.shell_logic(&h.ctx);
        assert_eq!(rig.app.launches.len(), 2, "queued, nothing ran yet");

        rig.signed_in();
        h.frame(&mut rig, vec![]);
        assert!(rig.app.launches.is_empty());
        assert_eq!(rig.app.section(), Section::Contacts);
        assert!(rig.app.send_to.is_some(), "the picker is open for the file");
        rig.events.send(ClientEvent::LoggedOut { reason: None });
        h.frame(&mut rig, vec![]);
        assert!(rig.app.send_to.is_none(), "it does not outlive the account");
        rig.signed_in();
        let sent: Vec<_> = rig.commands.try_iter().collect();
        assert!(
            sent.iter().any(|c| matches!(
                c,
                Command::Contacts(zalor_model::ContactsCommand::FindByPhone { phone })
                    if phone == "0912345678"
            )),
            "{sent:?}"
        );

        rig.app.section = Section::Contacts;
        rig.app.launches.push(LaunchIntent::NewMessage);
        h.frame(&mut rig, vec![]);
        assert_eq!(rig.app.section(), Section::Messages);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Files handed over while signed out wait only so long, and never pass to the next account.
    #[test]
    fn files_waiting_for_a_sign_in_expire() {
        let mut h = Headless::new();
        let mut rig = Rig::new();
        let files = || LaunchIntent::SendFiles(vec![std::env::current_exe().unwrap()]);
        rig.app.launches = vec![files(), LaunchIntent::NewMessage];
        h.frame(&mut rig, vec![]);
        assert_eq!(rig.app.launches.len(), 2, "kept for a while");
        let past = time_fmt::now().millis() - crate::platform::SIGNED_OUT_SHARE_MS;
        rig.app.send_files_since = Some(past);
        h.frame(&mut rig, vec![]);
        assert_eq!(rig.app.launches, [LaunchIntent::NewMessage]);

        // A clock set back does not keep them.
        rig.app.launches = vec![files()];
        rig.app.send_files_since = Some(time_fmt::now().millis() + 60_000);
        h.frame(&mut rig, vec![]);
        assert!(rig.app.launches.is_empty());

        // Expired between the last signed-out frame and the sign-in.
        rig.app.launches = vec![files()];
        rig.app.send_files_since = Some(past);
        rig.signed_in();
        h.frame(&mut rig, vec![]);
        assert!(rig.app.send_to.is_none() && rig.app.launches.is_empty());
    }

    /// The document window opens, closes to the tray, reopens on a notification click with the
    /// conversation open, and quits from the tray; the hooks see each step.
    #[test]
    fn window_lifecycle_reaches_model_and_hooks() {
        let h = Headless::new();
        let (mut rig, shell, seen) = with_desktop(Rig::new());
        rig.signed_in();
        rig.events.send(ClientEvent::ConversationsLoaded(vec![
            conv("a", 2),
            conv("b", 3),
        ]));
        rig.pump();
        rig.app.shell_logic(&h.ctx);
        assert_eq!(seen.borrow().started, 1);
        assert_eq!(last_status(&seen).unread, 5);
        assert!(rig.app.window_open());
        // Open but not focused yet.
        assert!(!last_status(&seen).attended());
        rig.app.lifecycle.observe(Some(true), Some(false));
        rig.app.sync();
        assert!(last_status(&seen).attended());

        // The user closes the window with close-to-tray on: it is no longer declared.
        let effects = rig.app.lifecycle.close_requested(|| true);
        rig.app.apply_effects(&h.ctx, effects);
        rig.app.sync();
        assert!(!rig.app.window_open() && !rig.app.quitting());
        let status = last_status(&seen);
        assert!(!status.visible && !status.attended());
        assert!(!rig.app.model().lock().state().is_attended());

        // While closed, events are still applied and reported.
        rig.events.send(ClientEvent::MessageReceived {
            conv: ConvId::new("b"),
            message: IncomingMessage {
                server_id: MsgId::new("m1"),
                local_id: None,
                sender: UserId::new("b"),
                ts: Timestamp(1_700_000_000_000),
                body: MessageBody::Text("alo".into()),
                reactions: zalor_model::Reactions::default(),
            },
        });
        rig.pump();
        rig.app.shell_logic(&h.ctx);
        assert_eq!(last_status(&seen).unread, 6);

        // A notification click reopens the window and opens the conversation.
        rig.events.send(nothing_hidden());
        rig.pump();
        assert!(shell.send(ShellRequest::OpenConversation(ConvId::new("b"))));
        rig.app.shell_logic(&h.ctx);
        assert!(rig.app.window_open());
        let status = last_status(&seen);
        assert_eq!((status.unread, status.active), (2, Some(ConvId::new("b"))));
        assert!(status.visible);

        // Quit from the tray.
        assert!(shell.send(ShellRequest::Quit));
        rig.app.shell_logic(&h.ctx);
        assert!(rig.app.quitting());
        eframe::App::on_exit(&mut rig.app);
        assert_eq!(seen.borrow().exiting, 1);
        assert_eq!(rig.commands.try_iter().last(), Some(Command::Shutdown));
    }

    /// A notification's "Mark as read" and inline reply act on the model without showing the
    /// window or opening the conversation.
    #[test]
    fn the_app_lock_holds_back_a_conversation_asked_for_by_a_notification() {
        use zalor_model::app_lock::{LockEntry, LockStore};
        let h = Headless::new();
        let rig = Rig::new();
        rig.signed_in();
        rig.events
            .send(ClientEvent::ConversationsLoaded(vec![conv("a", 1)]));
        rig.events.send(nothing_hidden());
        rig.pump();
        let (mut rig, shell, _seen) = with_desktop(rig);
        let mut store = LockStore::default();
        store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
        assert!(rig.app.lock.lock_now("me", &store));

        shell.send(ShellRequest::OpenConversation(ConvId::new("a")));
        rig.app.shell_logic(&h.ctx);
        let model = rig.app.model.clone();
        assert_eq!(model.lock().state().active(), None, "held while locked");

        // Unlocked (here by the passcode going away).
        let who = crate::app_lock_ui::Who::SignedIn("me");
        rig.app.lock.sync(who, &LockStore::default(), 1.0);
        rig.app.shell_logic(&h.ctx);
        assert_eq!(model.lock().state().active(), Some(&ConvId::new("a")));
    }

    /// A call can be ended from the lock screen, which shows neither who it is nor any chat.
    #[test]
    fn a_call_can_be_hung_up_from_the_lock_screen() {
        use crate::i18n::t;
        use zalor_model::app_lock::{LockEntry, LockStore};
        let mut h = Headless::new();
        let mut rig = Rig::new();
        rig.signed_in();
        rig.events
            .send(ClientEvent::ConversationsLoaded(vec![conv("Quyên", 1)]));
        rig.pump();
        rig.app
            .model()
            .lock()
            .call_intent(|state| state.start_call(&ConvId::new("Quyên")));
        let call = rig
            .app
            .model()
            .lock()
            .state()
            .call()
            .cloned()
            .expect("call");
        let mut store = LockStore::default();
        store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
        rig.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
        assert!(rig.app.lock.lock_now("me", &store));
        h.frame(&mut rig, vec![]);
        h.frame(&mut rig, vec![]);

        let painted = h.painted(&mut rig);
        assert!(painted.contains_key(t("call.hang_up")), "{painted:?}");
        assert!(painted.contains_key(t("call.mute")));
        assert_eq!(call.peer_name, "Quyên");
        assert!(
            !painted.keys().any(|text| text.contains(&call.peer_name)),
            "no name: {painted:?}"
        );
        let at = painted[t("call.hang_up")];
        h.click(&mut rig, at);
        assert!(rig.app.lock.is_locked(), "still locked");
        let ended = rig.app.model().lock().state().call().map(|c| c.phase);
        assert!(
            matches!(ended, None | Some(zalor_model::CallPhase::Ending)),
            "{ended:?}"
        );
    }

    /// While our camera or screen is being sent behind the lock, the lock screen says so and can
    /// stop it; it can start neither again.
    #[test]
    fn the_lock_screen_shows_and_stops_what_is_being_sent() {
        use crate::i18n::t;
        use zalor_model::app_lock::{LockEntry, LockStore};
        use zalor_model::{CallPhase, ScreenSource};
        for share in [false, true] {
            let mut h = Headless::new();
            let mut rig = Rig::new();
            rig.signed_in();
            for event in [
                ClientEvent::CallStarted {
                    call_id: 5,
                    conv: ConvId::new("u:1"),
                    peer: zalor_model::UserId::new("1"),
                    video: true,
                },
                ClientEvent::CallPhase {
                    call_id: 5,
                    phase: CallPhase::Connected,
                    at: time_fmt::now(),
                },
            ] {
                rig.events.send(event);
            }
            rig.pump();
            if share {
                let screen = ScreenSource::Monitor {
                    id: 1,
                    name: "Built-in".into(),
                };
                let model = rig.app.model();
                model
                    .lock()
                    .call_intent(|state| state.share_screen(Some(screen)));
            }
            let mut store = LockStore::default();
            store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
            rig.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
            assert!(rig.app.lock.lock_now("me", &store));
            h.frame(&mut rig, vec![]);
            h.frame(&mut rig, vec![]);
            let call = |rig: &Rig| rig.app.model().lock().state().call().cloned().unwrap();
            assert!(call(&rig).camera_on, "locking leaves the camera as it was");

            let (mark, stop) = if share {
                (t("call.lock_sharing_on"), t("call.stop_sharing"))
            } else {
                (t("call.lock_camera_on"), t("call.camera_off"))
            };
            let painted = h.painted(&mut rig);
            assert!(painted.contains_key(mark), "{painted:?}");
            h.click(&mut rig, painted[stop]);
            let after = call(&rig);
            assert!(!after.sharing && !after.camera_on, "{share}");
            assert!(rig.app.lock.is_locked());
            let painted = h.painted(&mut rig);
            for gone in [
                t("call.lock_camera_on"),
                t("call.lock_sharing_on"),
                t("call.camera_on"),
                t("call.camera_off"),
                t("call.stop_sharing"),
            ] {
                assert!(!painted.contains_key(gone), "{gone}: {painted:?}");
            }
        }
    }

    /// An Accept while the app is locked waits for the unlock: the lock screen says a call is
    /// waiting (not from whom), and the call is answered only if it still rings by then.
    #[test]
    fn accept_on_a_locked_app_waits_for_the_unlock() {
        use crate::i18n::t;
        use zalor_model::app_lock::{LockEntry, LockStore};
        let mut store = LockStore::default();
        store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
        // How the wait ends: an unlock, a decline, or the caller giving up.
        for end in ["unlock", "decline", "over"] {
            let mut h = Headless::new();
            let (mut rig, shell, _seen) = with_desktop(Rig::new());
            rig.signed_in();
            rig.events.send(ClientEvent::CallIncoming {
                call_id: 9,
                conv: ConvId::new("u:lan"),
                peer: UserId::new("lan"),
                peer_name: "Quyên".into(),
                video: true,
            });
            rig.pump();
            rig.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
            assert!(rig.app.lock.lock_now("me", &store));
            rig.commands.try_iter().for_each(drop);

            shell.send(ShellRequest::AnswerCall { call_id: 9 });
            rig.app.shell_logic(&h.ctx);
            assert!(rig.app.window_open());
            h.frame(&mut rig, vec![]);
            h.frame(&mut rig, vec![]);
            assert_eq!(rig.commands.try_iter().count(), 0, "not behind the lock");
            let painted = h.painted(&mut rig);
            assert!(painted.contains_key(t("call.lock_waiting")), "{painted:?}");
            assert!(
                !painted.keys().any(|text| text.contains("Quyên")),
                "no name: {painted:?}"
            );

            match end {
                "decline" => h.click(&mut rig, painted[t("call.decline")]),
                "over" => {
                    rig.events.send(ClientEvent::CallEnded {
                        call_id: Some(9),
                        conv: ConvId::new("u:lan"),
                        peer: UserId::new("lan"),
                        outgoing: false,
                        video: true,
                        duration_s: 0,
                        ts: Timestamp(1),
                        outcome: zalor_model::CallOutcome::Missed,
                    });
                    rig.pump();
                }
                _ => {}
            }
            rig.commands.try_iter().for_each(drop);
            // Unlocked (here by the passcode going away).
            rig.app.app_prefs.app_lock = std::sync::Arc::default();
            h.frame(&mut rig, vec![]);
            rig.app.shell_logic(&h.ctx);
            let answered = rig.commands.try_iter().any(|c| c == Command::AnswerCall);
            assert_eq!(answered, end == "unlock", "{end}");
        }
    }

    /// With no set of hidden chats, the list says so instead of showing a chat, and offers to
    /// ask again.
    #[test]
    fn chats_are_not_listed_until_the_hidden_ones_are_known() {
        use crate::i18n::t;
        use zalor_model::ListEvent;
        let mut h = Headless::new();
        let mut rig = Rig::new();
        rig.signed_in();
        for event in [
            ClientEvent::List(ListEvent::HiddenPending),
            ClientEvent::ConversationsLoaded(vec![conv("Quyên", 3)]),
        ] {
            rig.events.send(event);
        }
        h.frame(&mut rig, vec![]);
        h.frame(&mut rig, vec![]);
        let painted = h.painted(&mut rig);
        assert!(
            painted.contains_key(t("chats.hidden_checking")),
            "{painted:?}"
        );
        assert!(!painted.keys().any(|text| text.contains("Quyên")));
        let (badge, named) = counted_unread(
            rig.app.model().lock().state(),
            &crate::mute::MuteList::default(),
            0,
        );
        assert_eq!((badge, named.len()), (0, 0));

        rig.events
            .send(ClientEvent::List(ListEvent::HiddenUnavailable));
        h.frame(&mut rig, vec![]);
        h.frame(&mut rig, vec![]);
        let painted = h.painted(&mut rig);
        assert!(
            painted.contains_key(t("chats.hidden_failed")),
            "{painted:?}"
        );
        assert!(!painted.keys().any(|text| text.contains("Quyên")));
        rig.commands.try_iter().for_each(drop);
        h.click(&mut rig, painted[t("common.retry")]);
        assert!(
            rig.commands
                .try_iter()
                .any(|c| c == Command::LoadConversations)
        );

        rig.events.send(nothing_hidden());
        h.frame(&mut rig, vec![]);
        h.frame(&mut rig, vec![]);
        let painted = h.painted(&mut rig);
        assert!(painted.keys().any(|text| text.contains("Quyên")));
    }

    /// Behind the lock, "Mark as read" and the reply of a notification do nothing.
    #[test]
    fn notification_reply_and_mark_read_are_refused_while_locked() {
        use zalor_model::app_lock::{LockEntry, LockStore};
        let mut store = LockStore::default();
        store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
        let mut rig = Rig::new();
        rig.signed_in();
        rig.events.send(nothing_hidden());
        rig.events
            .send(ClientEvent::ConversationsLoaded(vec![conv("a", 2)]));
        rig.pump();
        rig.app.app_prefs.app_lock = std::sync::Arc::new(store.clone());
        assert!(rig.app.lock.lock_now("me", &store));
        rig.commands.try_iter().for_each(drop);
        let reply = ShellRequest::Reply {
            conv: ConvId::new("a"),
            text: "ok".into(),
        };
        for request in [ShellRequest::MarkRead(ConvId::new("a")), reply.clone()] {
            rig.app.conversation_request(&request);
        }
        assert_eq!(rig.commands.try_iter().count(), 0);
        assert_eq!(rig.app.model().lock().state().total_unread(), 2);
        // The same request works unlocked.
        rig.app.lock = crate::app_lock_ui::AppLock::new(&LockStore::default());
        rig.app.conversation_request(&reply);
        assert!(rig.commands.try_iter().count() > 0);
        assert_eq!(rig.app.model().lock().state().total_unread(), 0);
    }

    /// A failed hidden-chat read can be overridden, with a warning; a hidden chat opened from
    /// elsewhere asks for the PIN.
    #[test]
    fn show_anyway_and_the_pin_question() {
        use crate::i18n::t;
        use zalor_model::ListEvent;
        let mut h = Headless::new();
        let mut rig = Rig::new();
        rig.signed_in();
        for event in [
            ClientEvent::List(ListEvent::HiddenPending),
            ClientEvent::ConversationsLoaded(vec![conv("Quyên", 3)]),
            ClientEvent::List(ListEvent::HiddenUnavailable),
        ] {
            rig.events.send(event);
        }
        h.frame(&mut rig, vec![]);
        h.frame(&mut rig, vec![]);
        let painted = h.painted(&mut rig);
        assert!(painted.contains_key(t("common.retry")));
        assert!(
            painted.contains_key(t("chats.show_anyway_warning")),
            "{painted:?}"
        );
        h.click(&mut rig, painted[t("chats.show_anyway")]);
        h.frame(&mut rig, vec![]);
        h.frame(&mut rig, vec![]);
        let painted = h.painted(&mut rig);
        assert!(painted.keys().any(|text| text.contains("Quyên")));

        rig.events
            .send(ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(
                "Quyên",
            )])));
        rig.events.send(ClientEvent::List(ListEvent::HiddenPin(Some(
            zalor_model::pin_hash("1234"),
        ))));
        rig.pump();
        rig.app
            .model()
            .lock()
            .state_mut()
            .open_conversation(&ConvId::new("Quyên"));
        h.frame(&mut rig, vec![]);
        h.frame(&mut rig, vec![]);
        let painted = h.painted(&mut rig);
        assert!(painted.contains_key(t("hidden.open_intro")), "{painted:?}");
        assert!(!painted.keys().any(|text| text.contains("Quyên")));
        h.frame(&mut rig, vec![egui::Event::Text("1234".into())]);
        h.click(&mut rig, painted[t("common.open")]);
        let active = rig.app.model().lock().state().active().cloned();
        assert_eq!(active, Some(ConvId::new("Quyên")));
    }

    #[test]
    fn files_past_the_pickers_limit_are_left_out() {
        let own = std::env::current_exe().unwrap();
        let gone = std::path::PathBuf::from("not-taken");
        let files = vec![own.clone(), gone.clone()];
        let dialog = SendToDialog::new(files.clone());
        assert_eq!(left_out(files.clone(), dialog.as_ref()), [gone]);
        assert_eq!(left_out(files.clone(), None), files);
    }

    fn nothing_hidden() -> ClientEvent {
        ClientEvent::List(zalor_model::ListEvent::HiddenSet(Vec::new()))
    }

    /// A notification tapped before the chat list and the hidden chats are in opens its chat
    /// when both have arrived, unless the chat is hidden or that takes too long.
    #[test]
    fn a_notification_waits_for_the_chat_list_and_the_hidden_chats() {
        use zalor_model::ListEvent;
        let h = Headless::new();
        let (mut rig, shell, _seen) = with_desktop(Rig::new());
        let tap = |id: &str| shell.send(ShellRequest::OpenConversation(ConvId::new(id)));
        let apply = |rig: &mut Rig, event: ClientEvent| {
            rig.events.send(event);
            rig.pump();
            rig.app.shell_logic(&h.ctx);
        };
        let loaded = |ids: &[&str]| {
            ClientEvent::ConversationsLoaded(ids.iter().map(|i| conv(i, 1)).collect())
        };
        let hidden = |id: &str| ClientEvent::List(ListEvent::HiddenSet(vec![ConvId::new(id)]));
        let active = |rig: &Rig| rig.app.model().lock().state().active().cloned();

        // Before the session is restored.
        assert!(tap("h"));
        rig.app.shell_logic(&h.ctx);
        rig.signed_in();
        rig.pump();
        // The list is in, but a chat in it may yet turn out to be hidden.
        apply(&mut rig, loaded(&["a", "h"]));
        assert_eq!(active(&rig), None);
        apply(&mut rig, hidden("h"));
        assert_eq!(active(&rig), None, "never opened");
        assert!(rig.app.held_open.is_none());

        assert!(tap("a"));
        rig.app.shell_logic(&h.ctx);
        assert_eq!(active(&rig), Some(ConvId::new("a")));

        // Too late, though nothing drew in between: forgotten.
        assert!(tap("b"));
        rig.app.shell_logic(&h.ctx);
        let waiting = rig.app.held_open.as_mut().and_then(|h| h.waiting.as_mut());
        waiting.expect("waiting").0 -= OPEN_WAIT_MS;
        apply(&mut rig, loaded(&["a", "b", "h"]));
        assert_eq!(active(&rig), Some(ConvId::new("a")));

        // Another account's hidden chats are not this one's.
        apply(&mut rig, ClientEvent::LoggedOut { reason: None });
        rig.signed_in();
        rig.pump();
        assert!(!rig.app.model().lock().state().hidden_known());
    }

    #[test]
    fn notification_buttons_act_without_opening_the_window() {
        let h = Headless::new();
        let (mut rig, shell, seen) = with_desktop(Rig::new());
        rig.signed_in();
        rig.events.send(ClientEvent::ConversationsLoaded(vec![
            conv("a", 2),
            conv("b", 3),
        ]));
        rig.pump();
        rig.app.shell_logic(&h.ctx);
        assert_eq!(last_status(&seen).unread, 5);
        assert_eq!(
            &*last_status(&seen).unread_convs,
            &[ConvId::new("a"), ConvId::new("b")]
        );
        let effects = rig.app.lifecycle.close_requested(|| true);
        rig.app.apply_effects(&h.ctx, effects);
        rig.app.sync();
        assert!(!rig.app.window_open());

        assert!(shell.send(ShellRequest::MarkRead(ConvId::new("a"))));
        rig.app.shell_logic(&h.ctx);
        assert!(
            !rig.app.window_open(),
            "marking read does not show the window"
        );
        assert_eq!(last_status(&seen).unread, 3);
        assert_eq!(&*last_status(&seen).unread_convs, &[ConvId::new("b")]);

        assert!(shell.send(ShellRequest::Reply {
            conv: ConvId::new("b"),
            text: "ok nhé".into(),
        }));
        rig.app.shell_logic(&h.ctx);
        assert!(!rig.app.window_open());
        assert!(rig.app.model().lock().state().active().is_none());
        assert_eq!(last_status(&seen).unread, 0, "a reply counts as reading");
        let sent = rig.commands.try_iter().any(|c| {
            matches!(c, Command::SendText { conv, text, .. }
                if conv == ConvId::new("b") && text == "ok nhé")
        });
        assert!(sent, "the reply goes out through the send path");
    }

    /// With a model attached to the sender, "Mark as read" and the inline reply are applied by
    /// `send` itself: no root pass (no frame) runs between the request and its effect.
    #[test]
    fn mark_read_and_reply_apply_without_a_frame() {
        let (rig, shell, _seen) = with_desktop(Rig::new());
        rig.signed_in();
        rig.events.send(ClientEvent::ConversationsLoaded(vec![
            conv("a", 2),
            conv("b", 3),
        ]));
        rig.pump();
        shell.attach_model(rig.app.model().clone());
        assert!(shell.send(ShellRequest::MarkRead(ConvId::new("a"))));
        assert_eq!(rig.app.model().lock().state().total_unread(), 3);
        assert!(shell.send(ShellRequest::Reply {
            conv: ConvId::new("b"),
            text: "ok".into(),
        }));
        assert_eq!(rig.app.model().lock().state().total_unread(), 0);
        assert!(
            rig.commands
                .try_iter()
                .any(|c| matches!(c, Command::SendText { .. }))
        );
    }

    /// A second launch while the window is closed reopens it.
    #[test]
    fn activation_while_closed_reopens() {
        let h = Headless::new();
        let (mut rig, shell, seen) = with_desktop(Rig::new());
        rig.app.shell_logic(&h.ctx);
        assert!(shell.send(ShellRequest::Hide));
        rig.app.shell_logic(&h.ctx);
        assert!(!rig.app.window_open());
        assert!(!last_status(&seen).visible);
        assert!(shell.send(ShellRequest::Show));
        rig.app.shell_logic(&h.ctx);
        assert!(rig.app.window_open());
        assert!(last_status(&seen).visible);
    }

    /// A failed window open stays in the tray when there is one, and Show tries again.
    #[test]
    fn failed_open_with_tray_stays_running() {
        let h = Headless::new();
        let (mut rig, shell, _seen) = with_desktop(Rig::new());
        let failure = eframe::ViewportOpenFailure {
            viewport_id: document_id(),
            stage: eframe::ViewportOpenStage::Surface,
            error: eframe::Error::UnsupportedConfiguration("test".into()),
        };
        eframe::App::on_viewport_open_failed(&mut rig.app, &failure);
        rig.app.shell_logic(&h.ctx);
        assert!(!rig.app.window_open() && !rig.app.quitting());
        shell.send(ShellRequest::Show);
        rig.app.shell_logic(&h.ctx);
        assert!(rig.app.window_open());
    }

    /// A second launch or a notification click brings its activation token to the open window; a
    /// request without one does not, and a stale token is not reused.
    #[test]
    fn activation_tokens_reach_the_window_with_the_request_that_raises_it() {
        let h = Headless::new();
        let (mut rig, shell, _seen) = with_desktop(Rig::new());
        let recorder = crate::activation::tests::Recorder::default();
        rig.app.activator = Box::new(recorder.clone());
        let got = || recorder.0.lock().unwrap().clone();

        shell.send_activated(Some("tok-launch".into()), ShellRequest::Raise);
        rig.app.shell_logic(&h.ctx);
        assert_eq!(got(), [(document_id(), "tok-launch".to_owned())]);

        shell.send_activated(
            Some("tok-click".into()),
            ShellRequest::OpenConversation(ConvId::new("a")),
        );
        rig.app.shell_logic(&h.ctx);
        assert_eq!(got().len(), 2);
        assert_eq!(got()[1].1, "tok-click");

        // The tray has no token: urgency only, nothing presented.
        shell.send(ShellRequest::Raise);
        shell.send(ShellRequest::Show);
        // A token with a request that does not show the window is not kept for the next one.
        shell.send_activated(
            Some("tok-stale".into()),
            ShellRequest::MarkRead(ConvId::new("a")),
        );
        shell.send(ShellRequest::Show);
        // An unusable token is not sent at all.
        shell.send_activated(Some("bad\ntoken".into()), ShellRequest::Raise);
        rig.app.shell_logic(&h.ctx);
        assert_eq!(got().len(), 2);
    }

    /// The centre of the first painted text equal to `want`.
    /// The last place `want` is painted as a whole text.
    fn last_text_center(shapes: &[egui::epaint::ClippedShape], want: &str) -> Option<egui::Pos2> {
        fn walk(shape: &egui::Shape, want: &str, out: &mut Option<egui::Pos2>) {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == want => {
                    *out = Some(t.pos + t.galley.rect.center().to_vec2());
                }
                egui::Shape::Vec(v) => {
                    for s in v {
                        walk(s, want, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = None;
        for s in shapes {
            walk(&s.shape, want, &mut out);
        }
        out
    }

    fn text_center(shapes: &[egui::epaint::ClippedShape], want: &str) -> Option<egui::Pos2> {
        fn walk(shape: &egui::Shape, want: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == want => {
                    Some(t.pos + t.galley.rect.center().to_vec2())
                }
                egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, want)),
                _ => None,
            }
        }
        shapes.iter().find_map(|s| walk(&s.shape, want))
    }

    /// Runs one frame and returns what it painted.
    fn frame_shapes(
        ctx: &egui::Context,
        rig: &mut Rig,
        time: f64,
        events: Vec<egui::Event>,
    ) -> Vec<egui::epaint::ClippedShape> {
        rig.pump();
        let input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 700.0),
            )),
            time: Some(time),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| rig.app.draw(ui));
        output.textures_delta.clear();
        output.shapes
    }

    /// Clicks the painted text `label` over two frames; returns the shapes after.
    fn click(
        ctx: &egui::Context,
        rig: &mut Rig,
        time: &mut f64,
        label: &str,
    ) -> Vec<egui::epaint::ClippedShape> {
        let shapes = frame_shapes(ctx, rig, *time, Vec::new());
        let pos = text_center(&shapes, label)
            .unwrap_or_else(|| panic!("{label:?} not painted: {:?}", painted_texts(&shapes)));
        click_at(ctx, rig, time, pos)
    }

    fn click_at(
        ctx: &egui::Context,
        rig: &mut Rig,
        time: &mut f64,
        pos: egui::Pos2,
    ) -> Vec<egui::epaint::ClippedShape> {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        *time += 0.05;
        frame_shapes(
            ctx,
            rig,
            *time,
            vec![egui::Event::PointerMoved(pos), button(true)],
        );
        *time += 0.05;
        frame_shapes(ctx, rig, *time, vec![button(false)])
    }

    /// The call button dials; the call bar shows ringing, then the duration with mute and
    /// hang up; a call line is left in the chat. An incoming call shows accept and decline.
    #[test]
    #[allow(clippy::too_many_lines)] // one scripted call, step by step
    fn call_bar_headless() {
        use zalor_model::{CallOutcome, CallPhase};

        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut time = 0.0;
        let mut rig = Rig::new();
        rig.signed_in();
        let lan = ConvId::new("u:lan");
        rig.events
            .send(ClientEvent::ConversationsLoaded(vec![Conversation::new(
                lan.clone(),
                ConversationKind::Direct {
                    peer: UserId::new("lan"),
                },
                "Lan",
            )]));
        rig.pump();
        rig.app.model().lock().state_mut().open_conversation(&lan);
        rig.commands.try_iter().for_each(drop);

        // The header's call button.
        let shapes = click(&ctx, &mut rig, &mut time, crate::icons::PHONE);
        assert_eq!(
            // The open chat's board loads too (group tools).
            rig.commands
                .try_iter()
                .filter(|c| {
                    !matches!(
                        c,
                        Command::GroupTools(_)
                            | Command::LoadLastOnline { .. }
                            | Command::Privacy(_)
                    )
                })
                .collect::<Vec<_>>(),
            [Command::StartCall {
                conv: lan.clone(),
                peer: UserId::new("lan"),
                video: false
            }]
        );
        let _ = shapes;
        time += 0.05;
        let texts = painted_texts(&frame_shapes(&ctx, &mut rig, time, Vec::new()));
        assert!(texts.iter().any(|t| t == "Calling…"), "{texts:?}");

        rig.events.send(ClientEvent::CallStarted {
            call_id: 42,
            conv: lan.clone(),
            peer: UserId::new("lan"),
            video: false,
        });
        rig.events.send(ClientEvent::CallPhase {
            call_id: 42,
            phase: CallPhase::Ringing,
            at: time_fmt::now(),
        });
        time += 0.05;
        let texts = painted_texts(&frame_shapes(&ctx, &mut rig, time, Vec::new()));
        assert!(texts.iter().any(|t| t == "Ringing…"), "{texts:?}");

        rig.events.send(ClientEvent::CallPhase {
            call_id: 42,
            phase: CallPhase::Connected,
            at: Timestamp(time_fmt::now().millis() - 65_000),
        });
        let shapes = click(&ctx, &mut rig, &mut time, "Mute");
        assert_eq!(
            rig.commands.try_iter().collect::<Vec<_>>(),
            [Command::SetCallMuted { muted: true }]
        );
        let texts = painted_texts(&shapes);
        assert!(
            texts.iter().any(|t| t.starts_with("1:0")),
            "no duration: {texts:?}"
        );
        click(&ctx, &mut rig, &mut time, "Hang up");
        assert_eq!(
            rig.commands.try_iter().collect::<Vec<_>>(),
            [Command::HangUpCall]
        );
        rig.events.send(ClientEvent::CallEnded {
            call_id: Some(42),
            conv: lan.clone(),
            peer: UserId::new("lan"),
            outgoing: true,
            video: false,
            outcome: CallOutcome::Completed,
            duration_s: 65,
            ts: time_fmt::now(),
        });
        let mut texts = Vec::new();
        for _ in 0..3 {
            time += 0.05;
            texts = painted_texts(&frame_shapes(&ctx, &mut rig, time, Vec::new()));
        }
        assert!(
            // The log draws its own call icon before the text.
            texts.iter().any(|t| t.ends_with("Outgoing call · 1:05")),
            "no call line: {texts:?}"
        );
        assert!(!texts.iter().any(|t| t == "Hang up"));

        // Incoming: accept and decline; Accept answers.
        rig.events.send(ClientEvent::CallIncoming {
            call_id: 43,
            conv: lan.clone(),
            peer: UserId::new("lan"),
            peer_name: String::new(),
            video: false,
        });
        // The prompt is a modal: its first frame only measures it.
        let mut texts = Vec::new();
        for _ in 0..2 {
            time += 0.05;
            texts = painted_texts(&frame_shapes(&ctx, &mut rig, time, Vec::new()));
        }
        for want in ["Incoming call", "Accept", "Decline"] {
            assert!(texts.iter().any(|t| t == want), "{want:?}: {texts:?}");
        }
        click(&ctx, &mut rig, &mut time, "Accept");
        assert_eq!(
            rig.commands.try_iter().collect::<Vec<_>>(),
            [Command::AnswerCall]
        );
        let texts = painted_texts(&frame_shapes(&ctx, &mut rig, time + 0.05, Vec::new()));
        assert!(texts.iter().any(|t| t == "Connecting…"), "{texts:?}");
    }

    /// The rail switches to contacts and back, the header toggles the info panel, and the
    /// rail's settings tile opens the settings dialog.
    #[test]
    fn rail_info_panel_and_dialogs_headless() {
        use zalor_model::Profile;

        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        crate::theme::apply(&ctx);
        let mut time = 0.0;
        let mut rig = Rig::new();
        rig.signed_in();
        let g = ConvId::new("g:1");
        rig.events
            .send(ClientEvent::ConversationsLoaded(vec![Conversation::new(
                g.clone(),
                ConversationKind::Group { member_count: 7 },
                "Nhóm",
            )]));
        rig.events.send(ClientEvent::ProfilesLoaded(vec![Profile {
            user_id: UserId::new("lan"),
            display_name: "Nguyễn Lan".into(),
            avatar_url: None,
        }]));
        rig.pump();
        rig.app.model().lock().state_mut().open_conversation(&g);

        // 1000 px leave too little room: the panel starts hidden; the header's toggle opens it,
        // and closes it again.
        let texts = painted_texts(&frame_shapes(&ctx, &mut rig, time, Vec::new()));
        assert!(!texts.iter().any(|t| t == "Group Info"), "{texts:?}");
        // The click lands while the panels are laid out; the next frame shows the change.
        let toggle = |rig: &mut Rig, time: &mut f64| {
            // The rail has one too; the header's is painted last.
            let shapes = frame_shapes(&ctx, rig, *time, Vec::new());
            let pos = last_text_center(&shapes, crate::icons::SIDEBAR_SIMPLE).expect("toggle");
            click_at(&ctx, rig, time, pos);
            *time += 0.05;
            painted_texts(&frame_shapes(&ctx, rig, *time, Vec::new()))
        };
        let texts = toggle(&mut rig, &mut time);
        assert!(texts.iter().any(|t| t == "Group Info"), "{texts:?}");
        assert!(texts.iter().any(|t| t.ends_with("7 members")), "{texts:?}");
        let texts = toggle(&mut rig, &mut time);
        assert!(!texts.iter().any(|t| t == "Group Info"), "{texts:?}");

        click(&ctx, &mut rig, &mut time, crate::icons::ADDRESS_BOOK);
        time += 0.05;
        let texts = painted_texts(&frame_shapes(&ctx, &mut rig, time, Vec::new()));
        assert!(texts.iter().any(|t| t == "Friends (1)"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "Nguyễn Lan"), "{texts:?}");
        click(&ctx, &mut rig, &mut time, crate::icons::CHAT_CIRCLE_DOTS);
        assert_eq!(rig.app.section, Section::Messages);

        // The list header's add-friend button opens the find-by-phone page in Contacts.
        click(&ctx, &mut rig, &mut time, crate::icons::USER_PLUS);
        assert_eq!(rig.app.section, Section::Contacts);
        time += 0.05;
        let texts = painted_texts(&frame_shapes(&ctx, &mut rig, time, Vec::new()));
        assert!(
            texts.iter().any(|t| t == "Add friend by phone number"),
            "{texts:?}"
        );
        click(&ctx, &mut rig, &mut time, crate::icons::CHAT_CIRCLE_DOTS);
        assert_eq!(rig.app.section, Section::Messages);

        click(&ctx, &mut rig, &mut time, crate::icons::GEAR_SIX);
        assert_eq!(rig.app.dialog, Some(Dialog::Settings(Page::General)));
        let mut texts = Vec::new();
        for _ in 0..2 {
            time += 0.05;
            texts = painted_texts(&frame_shapes(&ctx, &mut rig, time, Vec::new()));
        }
        for want in ["Settings", "Appearance", "Theme"] {
            assert!(texts.iter().any(|t| t == want), "{want:?}: {texts:?}");
        }
        click(&ctx, &mut rig, &mut time, "Sync & backup");
        assert_eq!(rig.app.dialog, Some(Dialog::Settings(Page::Sync)));
    }

    fn set_commands(rig: &Rig) -> Vec<(String, Option<i64>)> {
        rig.commands
            .try_iter()
            .filter_map(|c| match c {
                Command::List(zalor_model::ListCommand::SetMute { conv, until_ms, .. }) => {
                    Some((conv.as_str().to_owned(), until_ms))
                }
                _ => None,
            })
            .collect()
    }

    /// A signed-in app whose settings hold `local` mutes (`synced`: the server list was read).
    fn mute_rig(local: &[(&str, i64)], synced: bool) -> Rig {
        let mut rig = Rig::new();
        rig.signed_in();
        rig.pump();
        let mut mutes = crate::mute::MuteList::default();
        for (conv, until) in local {
            mutes.mute(conv, *until);
        }
        let model = rig.app.model().clone();
        rig.app = UiApp::new(model).with_app_prefs(AppPrefs {
            account: Some("me".into()),
            mutes: Arc::new(mutes),
            mutes_synced: synced,
            ..AppPrefs::default()
        });
        rig.commands.try_iter().for_each(drop);
        rig
    }

    fn server_mutes(rig: &Rig, entries: &[(&str, i64)]) {
        rig.events
            .send(ClientEvent::List(zalor_model::ListEvent::MutesLoaded(
                entries
                    .iter()
                    .map(|(conv, until)| zalor_model::MuteEntry {
                        conv: ConvId::new(*conv),
                        until_ms: *until,
                    })
                    .collect(),
            )));
        rig.pump();
    }

    /// The first server list joins the local mutes and pushes the ones it lacks, once.
    #[test]
    fn the_first_server_mute_list_merges_and_pushes_the_local_ones_once() {
        use crate::mute::FOREVER;
        let mut rig = mute_rig(&[("u:old", FOREVER), ("g:both", FOREVER)], false);
        server_mutes(&rig, &[("g:both", FOREVER), ("g:new", FOREVER)]);
        rig.app.sync();
        let mutes = &rig.app.app_prefs.mutes;
        let now = time_fmt::now().millis();
        for conv in ["u:old", "g:both", "g:new"] {
            assert!(mutes.is_muted(conv, now), "{conv}");
        }
        assert!(rig.app.app_prefs.mutes_synced);
        assert_eq!(set_commands(&rig), [("u:old".to_owned(), Some(FOREVER))]);
        // Nothing more on the next pass.
        rig.app.sync();
        assert!(set_commands(&rig).is_empty());
    }

    /// Later lists are the server's word: a mute another device took off goes here too.
    #[test]
    fn a_later_server_list_replaces_the_local_mutes() {
        use crate::mute::FOREVER;
        let mut rig = mute_rig(&[("u:old", FOREVER)], true);
        server_mutes(&rig, &[("g:new", FOREVER)]);
        rig.app.sync();
        let now = time_fmt::now().millis();
        assert!(!rig.app.app_prefs.mutes.is_muted("u:old", now));
        assert!(rig.app.app_prefs.mutes.is_muted("g:new", now));
        assert!(
            set_commands(&rig).is_empty(),
            "the server's list is not echoed back"
        );
        // Two conversations changed on another device.
        rig.events
            .send(ClientEvent::List(zalor_model::ListEvent::MuteChanged {
                conv: ConvId::new("g:new"),
                until_ms: None,
            }));
        rig.events
            .send(ClientEvent::List(zalor_model::ListEvent::MuteChanged {
                conv: ConvId::new("u:a"),
                until_ms: Some(now + 60_000),
            }));
        rig.pump();
        rig.app.sync();
        let mutes = &rig.app.app_prefs.mutes;
        assert!(!mutes.is_muted("g:new", now) && mutes.is_muted("u:a", now));
        assert!(set_commands(&rig).is_empty());
    }

    /// A mute or unmute the user makes (row menu, info panel, Settings) is written once.
    #[test]
    fn the_users_mutes_and_unmutes_are_written_to_the_server() {
        use crate::mute::FOREVER;
        let mut rig = mute_rig(&[], true);
        let now = time_fmt::now().millis();
        {
            let mutes = Arc::make_mut(&mut rig.app.app_prefs.mutes);
            mutes.mute("u:a", now + 3_600_000);
            mutes.mute("g:b", FOREVER);
            // One that has run out is not worth sending.
            mutes.mute("u:expired", now - 1);
        }
        rig.app.sync();
        let mut sent = set_commands(&rig);
        sent.sort();
        assert_eq!(
            sent,
            [
                ("g:b".to_owned(), Some(FOREVER)),
                ("u:a".to_owned(), Some(now + 3_600_000))
            ]
        );
        rig.app.sync();
        assert!(set_commands(&rig).is_empty(), "once");
        Arc::make_mut(&mut rig.app.app_prefs.mutes).unmute("u:a");
        rig.app.sync();
        assert_eq!(set_commands(&rig), [("u:a".to_owned(), None)]);
    }

    fn sign_in_as(rig: &mut Rig, uid: &str) {
        rig.events.send(ClientEvent::LoggedOut { reason: None });
        rig.events.send(ClientEvent::LoggedIn(Account {
            user_id: UserId::new(uid),
            display_name: uid.into(),
            phone: None,
            avatar_url: None,
        }));
        rig.pump();
    }

    /// One account's mutes, quick contacts and consent are never another's, and none of its
    /// mutes is written to the other's server settings.
    #[test]
    fn another_account_gets_none_of_the_mutes_and_none_are_sent_for_it() {
        use crate::mute::FOREVER;
        // Not yet synced: its first server list is what would push local mutes up.
        let mut rig = mute_rig(&[("u:mine", FOREVER)], false);
        Arc::make_mut(&mut rig.app.app_prefs.translate_allowed).insert("u:mine".into());
        Arc::make_mut(&mut rig.app.app_prefs.favorites).insert("u:mine".into());
        rig.app.sync();
        // The news of a mute the first account's server sent last, not yet applied.
        rig.events
            .send(ClientEvent::List(zalor_model::ListEvent::MuteChanged {
                conv: ConvId::new("u:late"),
                until_ms: Some(FOREVER),
            }));
        rig.pump();
        sign_in_as(&mut rig, "other");
        rig.commands.try_iter().for_each(drop);
        rig.app.sync();
        let prefs = &rig.app.app_prefs;
        assert!(prefs.mutes.is_empty() && !prefs.mutes_synced);
        assert!(prefs.translate_allowed.is_empty() && prefs.favorites.is_empty());
        server_mutes(&rig, &[("g:theirs", FOREVER)]);
        rig.app.sync();
        assert!(
            set_commands(&rig).is_empty(),
            "nothing of the first account"
        );
        let prefs = &rig.app.app_prefs;
        assert_eq!(prefs.mutes.len(), 1);
        assert_eq!(prefs.accounts["me"].mutes.len(), 1);
        // Back to the first: everything is as it was, and still nothing to send.
        sign_in_as(&mut rig, "me");
        rig.commands.try_iter().for_each(drop);
        rig.app.sync();
        let prefs = &rig.app.app_prefs;
        assert!(prefs.mutes.is_muted("u:mine", 0) && !prefs.mutes.is_muted("g:theirs", 0));
        assert!(prefs.translate_allowed.contains("u:mine"));
        assert!(set_commands(&rig).is_empty());
    }

    fn account_prefs(mutes: &[&str]) -> crate::AccountPrefs {
        let mut prefs = crate::AccountPrefs::default();
        for conv in mutes {
            prefs.mutes.mute(conv, crate::mute::FOREVER);
        }
        prefs
    }

    /// A session that expired and is signed in again by somebody else: nothing of the first
    /// account is sent, before, during or after.
    #[test]
    fn another_account_after_an_expired_session_is_sent_none_of_the_mutes() {
        let mut rig = mute_rig(&[("u:mine", crate::mute::FOREVER)], false);
        rig.app.sync();
        rig.events.send(ClientEvent::SessionExpired);
        rig.pump();
        rig.app.sync();
        assert!(rig.app.model().lock().state_mut().log_in_again().is_some());
        rig.app.sync();
        assert!(rig.app.app_prefs.mutes.is_empty(), "nobody is signed in");
        rig.events.send(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("other"),
            display_name: "Khác".into(),
            phone: None,
            avatar_url: None,
        }));
        rig.pump();
        rig.app.sync();
        server_mutes(&rig, &[("g:theirs", crate::mute::FOREVER)]);
        rig.app.sync();
        assert!(set_commands(&rig).is_empty());
        assert_eq!(rig.app.app_prefs.mutes.len(), 1);
        assert!(rig.app.app_prefs.accounts["me"].mutes.is_muted("u:mine", 0));
    }

    /// At start, before and after the cached account is known and until the server's list is
    /// read, however late: only that account's own mutes are ever held, and nothing is sent
    /// while offline.
    #[test]
    fn a_slow_or_offline_start_sends_nothing_of_another_account() {
        let mut rig = Rig::new();
        let accounts = [
            ("me".to_owned(), account_prefs(&["u:mine"])),
            ("other".to_owned(), account_prefs(&["u:theirs"])),
        ];
        let model = rig.app.model().clone();
        rig.app = UiApp::new(model).with_app_prefs(AppPrefs {
            accounts: Arc::new(accounts.into()),
            ..AppPrefs::default()
        });
        for _ in 0..3 {
            rig.app.sync();
        }
        assert!(rig.app.app_prefs.mutes.is_empty() && set_commands(&rig).is_empty());
        rig.events.send(ClientEvent::LoggedIn(Account {
            user_id: UserId::new("other"),
            display_name: "Khác".into(),
            phone: None,
            avatar_url: None,
        }));
        rig.pump();
        for _ in 0..3 {
            rig.app.sync();
        }
        assert!(rig.app.app_prefs.mutes.is_muted("u:theirs", 0));
        assert!(!rig.app.app_prefs.mutes.is_muted("u:mine", 0));
        assert!(set_commands(&rig).is_empty(), "no list from the server yet");
        server_mutes(&rig, &[]);
        rig.app.sync();
        let sent: Vec<String> = set_commands(&rig).into_iter().map(|c| c.0).collect();
        assert_eq!(sent, ["u:theirs"]);
    }

    /// A window signed in as "me" with one quick contact and one bank account of an earlier
    /// version waiting for an owner.
    fn ownerless_rig(dir: &std::path::Path) -> (Rig, Headless) {
        use crate::attach::store::PrefsStore;
        let file = dir.join("attachments.json");
        std::fs::write(
            &file,
            r#"{"bank_accounts":[{"bin":"970436","bank_name":"Vietcombank",
                "account_number":"0123456789","holder":"NGUYEN VAN A","is_default":true}]}"#,
        )
        .unwrap();
        PrefsStore::at(&file).migrate().unwrap();
        let mut unowned = crate::AccountPrefs::default();
        unowned.favorites.insert("u:c".into());
        let mut rig = Rig::new();
        let model = rig.app.model().clone();
        rig.app = UiApp::new(model).with_app_prefs(AppPrefs {
            unowned: Some(Arc::new(unowned)),
            ..AppPrefs::default()
        });
        rig.app.attach = AttachUi::new(
            PrefsStore::at(&file),
            Box::new(crate::attach::capture::NoCapture),
        );
        rig.signed_in();
        let mut ui = Headless::new();
        for _ in 0..3 {
            ui.frame(&mut rig, Vec::new());
        }
        (rig, ui)
    }

    fn press_text(rig: &mut Rig, ui: &mut Headless, text: &str) {
        let shown = ui.painted(rig);
        let pos = *shown
            .get(text)
            .unwrap_or_else(|| panic!("{text}: {:?}", shown.keys()));
        ui.click(rig, pos);
        ui.frame(rig, Vec::new());
    }

    #[test]
    fn data_without_an_owner_is_asked_about_once_and_taken_only_on_a_yes() {
        use crate::i18n::t;
        for yes in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let (mut rig, mut ui) = ownerless_rig(dir.path());
            let shown = ui.painted(&mut rig);
            let joined: String = shown.keys().cloned().collect();
            assert!(joined.contains("\u{2022}\u{2022}6789"), "{joined}");
            assert!(!joined.contains("0123456789") && !joined.contains("NGUYEN"));
            assert!(rig.app.app_prefs.favorites.is_empty(), "not before a yes");
            let answer = if yes {
                t("ownerless.mine")
            } else {
                t("ownerless.not_mine")
            };
            press_text(&mut rig, &mut ui, answer);
            assert!(!ui.painted(&mut rig).contains_key(t("ownerless.not_mine")));
            assert_eq!(rig.app.app_prefs.favorites.contains("u:c"), yes);
            assert_eq!(rig.app.attach.unowned_banks().is_empty(), yes);
            let unowned = rig.app.app_prefs.unowned.clone().unwrap();
            assert_eq!(unowned.favorites.is_empty(), yes, "kept aside on a no");
            assert_eq!(rig.app.app_prefs.unowned_declined.is_empty(), yes);
            // The settings card still reaches it, and only a confirmed delete removes it.
            let found = rig.app.ownerless(false);
            assert_eq!(found.any(), !yes);
            if !yes {
                rig.app.delete_ownerless();
                assert!(!rig.app.ownerless(false).any());
                assert!(!dir.path().join("attachments/unowned-data.json").exists());
            }
        }
    }

    #[test]
    fn closing_the_question_answers_nothing_and_another_account_is_asked_too() {
        use crate::i18n::t;
        let dir = tempfile::tempdir().unwrap();
        let (mut rig, mut ui) = ownerless_rig(dir.path());
        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        ui.frame(&mut rig, vec![escape]);
        assert!(!ui.painted(&mut rig).contains_key(t("ownerless.mine")));
        assert!(rig.app.app_prefs.unowned_declined.is_empty());
        assert_eq!(rig.app.attach.unowned_banks().len(), 1);
        sign_in_as(&mut rig, "other");
        for _ in 0..3 {
            ui.frame(&mut rig, Vec::new());
        }
        press_text(&mut rig, &mut ui, t("ownerless.not_mine"));
        // Back to the first account: it has not said no.
        sign_in_as(&mut rig, "me");
        for _ in 0..3 {
            ui.frame(&mut rig, Vec::new());
        }
        assert!(ui.painted(&mut rig).contains_key(t("ownerless.mine")));
    }

    /// Text typed and not sent, and a search, stay with the account that typed them, also for
    /// a conversation both accounts have.
    #[test]
    fn unsent_text_does_not_reach_the_next_account() {
        let mut rig = Rig::new();
        let mut ui = Headless::new();
        let conv = ConvId::new("u:both");
        let open = |rig: &mut Rig, ui: &mut Headless| {
            rig.events
                .send(ClientEvent::ConversationsLoaded(vec![Conversation::new(
                    ConvId::new("u:both"),
                    ConversationKind::Direct {
                        peer: UserId::new("both"),
                    },
                    "Bạn chung",
                )]));
            rig.events.send(ClientEvent::DraftsLoaded(Vec::new()));
            rig.pump();
            rig.app
                .model()
                .lock()
                .state_mut()
                .open_conversation(&ConvId::new("u:both"));
            for _ in 0..3 {
                ui.frame(rig, Vec::new());
            }
        };
        rig.signed_in();
        open(&mut rig, &mut ui);
        rig.app.model().lock().state_mut().open_conversation(&conv);
        crate::composer::request_prefill(&ui.ctx, conv.clone(), "riêng của tôi".into());
        for _ in 0..3 {
            ui.frame(&mut rig, Vec::new());
        }
        let first = ui.painted(&mut rig);
        assert!(first.contains_key("riêng của tôi"), "{:?}", first.keys());

        sign_in_as(&mut rig, "other");
        ui.frame(&mut rig, Vec::new());
        open(&mut rig, &mut ui);
        let shown = ui.painted(&mut rig);
        assert!(shown.contains_key("Bạn chung"), "{:?}", shown.keys());
        assert!(!shown.contains_key("riêng của tôi"), "{:?}", shown.keys());
    }

    /// A friend request raises a desktop notice of its own kind.
    #[test]
    fn a_friend_request_makes_a_request_notice() {
        let rig = Rig::new();
        rig.signed_in();
        rig.pump();
        let request = zalor_model::FriendRequest {
            user: UserId::new("x"),
            name: "Châu".into(),
            avatar_url: None,
            message: "Chào bạn".into(),
            at: Some(Timestamp(5)),
            source: None,
        };
        let mut core = rig.app.model().lock();
        let notice = core
            .apply(ClientEvent::Contacts(
                zalor_model::ContactsEvent::RequestReceived(request),
            ))
            .map(|(n, _)| n)
            .expect("a notice");
        assert!(notice.request);
        assert_eq!(
            (notice.sender_name.as_str(), notice.preview.as_str()),
            ("Châu", "Chào bạn")
        );
        assert_eq!(notice.conv, ConvId::new("u:x"));
        assert_eq!(core.state().contacts().unseen_count(), 1);
    }

    /// A notification's Decline reaches the model only for the call that rings.
    #[test]
    fn call_notification_buttons() {
        let h = Headless::new();
        let (mut rig, shell, _seen) = with_desktop(Rig::new());
        rig.signed_in();
        rig.events.send(ClientEvent::CallIncoming {
            call_id: 9,
            conv: ConvId::new("u:lan"),
            peer: UserId::new("lan"),
            peer_name: "Lan".into(),
            video: false,
        });
        rig.pump();
        rig.commands.try_iter().for_each(drop);
        shell.send(ShellRequest::DeclineCall { call_id: 8 });
        rig.app.shell_logic(&h.ctx);
        assert_eq!(rig.commands.try_iter().count(), 0);
        shell.send(ShellRequest::AnswerCall { call_id: 9 });
        rig.app.shell_logic(&h.ctx);
        assert_eq!(
            rig.commands.try_iter().collect::<Vec<_>>(),
            [Command::AnswerCall]
        );
        assert!(rig.app.window_open());
    }
}
