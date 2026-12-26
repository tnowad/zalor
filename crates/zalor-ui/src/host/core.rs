//! What a surface draws, and when it must draw nothing.

use std::sync::atomic::{AtomicU64, Ordering};

use egui::{Context, Ui};
use zalor_model::{ConvId, Session, State, SurfaceId};

use super::HostPrefs;
use super::SurfaceChange;
use crate::app::{Layer, UiApp};
use crate::app_lock_ui;
use crate::app_prefs::AppPrefs;
use crate::model::ModelCore;
use crate::model::SharedModel;

/// Why a surface shows nothing of its chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocked {
    /// No settings yet, or nothing has said whether the app is locked.
    NotReady,
    /// Nobody is signed in yet, or the accounts are being switched.
    NoAccount,
    /// The account the surface was showing is not the one signed in any more.
    AccountGone,
    /// The app is locked.
    Locked,
    /// An app lock is set: a chat beside the window that asks for it is not offered at all.
    LockSet,
    /// Which chats are hidden is not known yet.
    Withheld,
    Hidden,
    /// A restored backup's question about the app lock is not answered yet.
    RestoredLock,
    /// The chat is not in the list (yet).
    NoChat,
    /// The main window is recording a voice message for this chat.
    Recording,
}

impl Blocked {
    /// Whether the surface should go away, rather than wait for this to pass.
    pub fn closes(self) -> bool {
        matches!(
            self,
            Self::Locked | Self::LockSet | Self::Hidden | Self::AccountGone
        )
    }
}

/// What the frame just drawn holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    Chat,
    /// Nothing of the account.
    Blank(Blocked),
}

/// The account whose chat may be drawn now.
pub(super) fn may_show(
    state: &State,
    prefs: &AppPrefs,
    conv: &ConvId,
    window: bool,
) -> Result<String, Blocked> {
    if !app_lock_ui::is_known() {
        return Err(Blocked::NotReady);
    }
    if app_lock_ui::is_locked() {
        return Err(Blocked::Locked);
    }
    let Session::SignedIn(account) = state.session() else {
        return Err(Blocked::NoAccount);
    };
    if state.switching_accounts() {
        return Err(Blocked::NoAccount);
    }
    let user = account.user_id.as_str();
    // Before anything says whether this chat is one of them.
    if state.hidden_withheld() {
        return Err(Blocked::Withheld);
    }
    if state.is_hidden(conv) {
        return Err(Blocked::Hidden);
    }
    // A window of its own follows the lock as the main window does; a bubble, which shows over
    // other apps, is not offered at all.
    if !window && !prefs.app_lock.is_empty() {
        return Err(Blocked::LockSet);
    }
    if crate::restored_lock::pending(user) {
        return Err(Blocked::RestoredLock);
    }
    if state.conversation(conv).is_none() {
        return Err(Blocked::NoChat);
    }
    Ok(user.to_owned())
}

/// A number no other surface of the process has; the pop-outs have 0.
fn next_id() -> SurfaceId {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    SurfaceId(NEXT.fetch_add(1, Ordering::Relaxed))
}

/// One chat on a surface. The platform gives it input and a `Ui` to draw into.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts of one surface"
)]
pub struct SurfaceCore {
    id: SurfaceId,
    model: SharedModel,
    app: UiApp,
    conv: ConvId,
    prefs: HostPrefs,
    /// The revision of the settings in effect, and whose view of them.
    applied: Option<(u64, String)>,
    /// The settings as given, to tell what the surface changed in them.
    given: Option<std::sync::Arc<AppPrefs>>,
    /// Whose chat this is, once shown.
    account: Option<String>,
    prepared: bool,
    /// Something was left for the main window: the host is to open the app.
    open_app: bool,
    /// The host cannot ask for the microphone: recording is done in the app.
    mic_elsewhere: bool,
    /// A chat window of the app, not a bubble.
    window: bool,
    /// What the window is to be called: the chat's name, or nothing while a passcode is set.
    title: String,
    /// What Back would close here, as of the last frame.
    top: Option<Layer>,
}

impl SurfaceCore {
    /// `account`: whose chat this is, as whoever asked for the surface knew it; else the one
    /// signed in now. Conversation ids repeat across accounts.
    pub fn new(
        model: SharedModel,
        conv: ConvId,
        account: Option<String>,
        prefs: HostPrefs,
    ) -> Self {
        let account = account.or_else(|| {
            let core = model.lock();
            core.state()
                .account()
                .map(|a| a.user_id.as_str().to_owned())
        });
        Self {
            id: next_id(),
            app: UiApp::follower(model.clone()),
            model,
            conv,
            prefs,
            applied: None,
            given: None,
            account,
            prepared: false,
            open_app: false,
            mic_elsewhere: false,
            window: false,
            title: String::new(),
            top: None,
        }
    }

    /// The user's UI zoom.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn zoom(&self) -> f32 {
        self.prefs.zoom()
    }

    pub fn conv(&self) -> &ConvId {
        &self.conv
    }

    /// Why nothing of the chat may be drawn now, without drawing.
    pub fn blocked(&self) -> Option<Blocked> {
        let model = self.model.clone();
        let core = model.lock();
        self.gate(core.state()).err()
    }

    /// Draws one frame. `in_front`: the surface is on the screen and has the user's attention,
    /// so what it shows is read.
    pub fn frame(&mut self, ui: &mut Ui, in_front: bool) -> Shown {
        let ctx = ui.ctx().clone();
        self.prepare(&ctx);
        // Before the lock is asked: use within the time puts it off, later use does not.
        if ui.input(|i| i.events.iter().any(crate::idle_lock::by_a_person)) {
            app_lock_ui::used();
        }
        let model = self.model.clone();
        let mut core = model.lock();
        // With no main window drawing, nobody else would.
        UiApp::clean_up_departed(&mut core);
        let gated = self.gate(core.state()).and_then(|shown| {
            // A voice message being recorded elsewhere would be joined by a second box.
            let recorded = core.recording_elsewhere(&self.conv, self.id);
            (!recorded).then_some(shown).ok_or(Blocked::Recording)
        });
        match gated {
            Ok((user, revision, prefs)) => {
                let now = (revision, user);
                if self.applied.as_ref() != Some(&now) {
                    let mut own = (*prefs).clone();
                    own.switch_account(Some(&now.1));
                    self.app.surface_prefs(&ctx, &now.1, own);
                    self.given = Some(std::sync::Arc::new(self.app.app_prefs().clone()));
                    self.account = Some(now.1.clone());
                    self.applied = Some(now);
                    // This pass's `Ui` still has the style of before the settings, and new
                    // fonts hold from the next pass: draw the frame again.
                    ui.reset_style();
                    ctx.request_discard("surface settings");
                }
                core.state_mut()
                    .set_shown_apart(self.id, vec![self.conv.clone()]);
                core.set_watched_by(self.id, in_front.then(|| self.conv.clone()));
                crate::voice::stop_if_gone(core.state(), &self.conv);
                super::set_mic_elsewhere(&ctx, self.mic_elsewhere);
                if core.state().call().is_some() {
                    self.app.surface_call();
                    #[cfg(not(target_arch = "wasm32"))]
                    crate::video_viewer::pause_from(&self.conv);
                    crate::voice::pause_from(&self.conv);
                }
                self.app
                    .surface_draw(ui, &mut core, self.id, &self.conv, in_front);
                if let Some(want) = self.app.take_surface_want()
                    && let Some(account) = &self.account
                {
                    core.wishes.put(account, want);
                    self.open_app = true;
                }
                // A bubble is named by its notification.
                let named = core.state().conversation(&self.conv).filter(|_| {
                    self.window
                        && self
                            .given
                            .as_ref()
                            .is_some_and(|prefs| prefs.app_lock.is_empty())
                });
                self.title = named.map(|c| c.name.clone()).unwrap_or_default();
                self.top = self.app.surface_top(&ctx, &mut core, &self.conv);
                let change = self
                    .given
                    .as_deref()
                    .and_then(|given| SurfaceChange::between(given, self.app.app_prefs()));
                // The lock can fall due with nothing else to draw: look again then.
                if let Some(wait) = app_lock_ui::idle_wait() {
                    ctx.request_repaint_after(wait);
                }
                drop(core);
                if let Some(change) = change {
                    self.keep(&change);
                }
                Shown::Chat
            }
            Err(why) => {
                crate::voice::pause_from(&self.conv);
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(command) = crate::video_viewer::close_from(core.state_mut(), &self.conv)
                {
                    core.dispatch(command);
                }
                if why == Blocked::AccountGone {
                    // The deck is this thread's: what the account played stops here.
                    crate::voice::forget();
                    crate::msg_select::forget(&ctx);
                }
                if why != Blocked::AccountGone {
                    self.app.surface_rest(&mut core, self.id, &self.conv);
                }
                if why.closes() || matches!(why, Blocked::LockSet | Blocked::RestoredLock) {
                    self.app.surface_refuse_picks();
                    // Another chat's picks go with a lock or the account, not with this chat
                    // being hidden: theirs are looked at on their own.
                    if why != Blocked::Hidden {
                        crate::attach::drop_parked();
                    }
                }
                core.forget_surface(self.id);
                self.top = None;
                drop(core);
                egui::CentralPanel::default().show(ui, |_| {});
                Shown::Blank(why)
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn app(&mut self) -> &mut UiApp {
        &mut self.app
    }

    /// Whether Back has something to close here.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn can_go_back(&self) -> bool {
        self.top.is_some()
    }

    /// Closes what Back closes. True when the key is to reach what is open as Escape.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn back(&mut self, ctx: &Context) -> bool {
        self.top
            .take()
            .is_some_and(|top| self.app.surface_back(ctx, top))
    }

    /// Whether the app is to be opened for something asked here, once.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn take_open_app(&mut self) -> bool {
        std::mem::take(&mut self.open_app)
    }

    /// A setting changed in this surface: the others see it, and the owner saves it.
    fn keep(&mut self, change: &SurfaceChange) {
        if let Some(given) = &mut self.given {
            change.apply(std::sync::Arc::make_mut(given));
        }
        self.prefs.amend(change);
        self.prefs.changed(change);
    }

    /// Makes this a chat window of the app. Call before anything is drawn.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn set_window(&mut self) {
        self.window = true;
    }

    /// What the window is to be called, as of the last frame.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn title(&self) -> &str {
        &self.title
    }

    /// Stops what this surface's chat sounds.
    pub(crate) fn silence(&mut self) {
        crate::voice::pause_from(&self.conv);
        self.app.surface_hush_preview();
        #[cfg(not(target_arch = "wasm32"))]
        crate::video_viewer::pause_from(&self.conv);
    }

    /// Whether a voice message, a video or a recording's preview of this chat is playing here.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn sounds(&mut self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        let video = crate::video_viewer::sounds(&self.conv);
        #[cfg(target_arch = "wasm32")]
        let video = false;
        video || crate::voice::sounds(&self.conv) || self.app.surface_previews()
    }

    /// Says the host cannot ask for the microphone.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn set_mic_elsewhere(&mut self) {
        self.mic_elsewhere = true;
    }

    /// The surface left the screen: nothing on it is being read.
    pub fn out_of_sight(&mut self) {
        // No notification controls a bubble's sound: it does not go on unseen.
        self.silence();
        let model = self.model.clone();
        // Its player and decoder too: the video goes on from there when it is shown again.
        #[cfg(not(target_arch = "wasm32"))]
        crate::video_viewer::release_from(&self.conv);
        let mut core = model.lock();
        core.set_watched_by(self.id, None);
        self.rest(&mut core);
    }

    /// Saves what was typed, unless the account is another one by now.
    fn rest(&mut self, core: &mut ModelCore) {
        let now = core.state().account().map(|a| a.user_id.as_str());
        if now == self.account.as_deref() {
            self.app.surface_rest(core, self.id, &self.conv);
        } else {
            self.app.surface_drop_recording();
        }
    }

    fn gate(&self, state: &State) -> Result<(String, u64, std::sync::Arc<AppPrefs>), Blocked> {
        let (revision, prefs) = self.prefs.read().ok_or(Blocked::NotReady)?;
        let user = may_show(state, &prefs, &self.conv, self.window);
        if let Some(had) = &self.account {
            let now = state.account().map(|a| a.user_id.as_str());
            if now != Some(had.as_str()) {
                return Err(Blocked::AccountGone);
            }
        }
        user.map(|user| (user, revision, prefs))
    }

    /// The fonts and the theme's colours, before the first pass.
    fn prepare(&mut self, ctx: &Context) {
        if !std::mem::replace(&mut self.prepared, true) {
            super::mark_surface(ctx);
            super::set_surface_chat(ctx, &self.conv);
            // Zalo's own icons, where a set was extracted: the app's window looks there too.
            #[cfg(target_os = "android")]
            crate::zalo_icons::attach_user_set(ctx);
            crate::fonts::install(ctx);
            crate::theme::apply(ctx);
            if crate::platform::budget::low_memory() {
                crate::look::set_light(ctx);
            }
        }
    }
}

impl Drop for SurfaceCore {
    fn drop(&mut self) {
        crate::voice::pause_from(&self.conv);
        let model = self.model.clone();
        let mut core = model.lock();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(command) = crate::video_viewer::close_from(core.state_mut(), &self.conv) {
            core.dispatch(command);
        }
        core.forget_surface(self.id);
        let keep = self.gate(core.state()).is_ok();
        self.app.surface_leave(&self.conv, keep);
        self.rest(&mut core);
    }
}
