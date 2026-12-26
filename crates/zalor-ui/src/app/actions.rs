//! The lock and sign-in screens, and what the window does with what its views report.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use super::*;
use crate::calls::pop_out::PopOut;
use crate::shell::ShellRequest;
use crate::tokens::pad;

/// Signs out, first removing the imported messages when that was asked for.
pub(super) fn sign_out(core: &mut ModelCore, imported: bool) {
    if imported {
        core.dispatch(Command::DeleteImportedHistory);
    }
    core.dispatch(Command::Logout);
}

impl UiApp {
    /// Follows the session for the app lock; while locked draws the lock screen and returns true:
    /// nothing of the account is drawn then (`_closeActivityWhenLock`).
    pub(super) fn lock_gate(&mut self, ui: &mut Ui, core: &mut ModelCore) -> bool {
        let time = ui.input(|i| i.time);
        let who = match core.state().session() {
            Session::SignedIn(account) => {
                crate::app_lock_ui::Who::SignedIn(account.user_id.as_str())
            }
            Session::QrLogin(_) => crate::app_lock_ui::Who::LoginScreen,
            Session::SignedOut => crate::app_lock_ui::Who::Unknown,
        };
        let was_locked = self.lock.is_locked();
        self.lock.sync(who, &self.app_prefs.app_lock, time);
        self.follow_idle(ui.ctx(), core.state());
        self.follow_lock(core, was_locked);
        if !self.lock.is_locked() {
            self.answer_pending(core);
            return false;
        }
        self.dialog = None;
        self.palette.close();
        self.popouts.close_all(&mut self.conversation, core);
        self.announcer.clear();
        core.set_watched(None);
        core.set_in_view(false);
        self.lock_screen(ui, core);
        true
    }

    /// The lock after a time without use; also run with the window closed to the tray.
    pub(super) fn follow_idle(&mut self, ctx: &egui::Context, state: &State) {
        #[cfg(not(target_arch = "wasm32"))]
        let video = crate::video_viewer::now_playing().is_some_and(|video| video.playing);
        #[cfg(target_arch = "wasm32")]
        let video = false;
        // A call somebody else is only ringing is not use: whoever keeps calling an unattended
        // zalor must not keep it open.
        let call = state
            .call()
            .is_some_and(|c| c.outgoing || c.connected_at.is_some());
        // Speaking a voice message hands-free.
        let recording = self.conversation.composer().mic_live() || self.popouts.mic_live();
        self.lock.follow_idle(
            ctx,
            state.account().map(|a| a.user_id.as_str()),
            &self.app_prefs.app_lock,
            self.app_prefs.lock_after_idle,
            call || recording || video,
        );
    }

    /// The question after a restore of a backup that was made with a lock, before the chats.
    pub(super) fn restored_lock_gate(&mut self, ui: &mut Ui, core: &mut ModelCore) -> bool {
        let Some(user) = core
            .state()
            .account()
            .map(|a| a.user_id.as_str().to_owned())
        else {
            return false;
        };
        let set = self.app_prefs.app_lock.get(&user).is_some();
        crate::restored_lock::note(&user, set);
        if !crate::restored_lock::pending(&user) {
            return false;
        }
        if set {
            crate::restored_lock::answered(&user);
            return false;
        }
        self.dialog = None;
        self.palette.close();
        self.popouts.close_all(&mut self.conversation, core);
        self.announcer.clear();
        core.set_watched(None);
        match crate::restored_lock::screen(ui) {
            Some(crate::restored_lock::Answer::Set) => {
                self.lock.open_dialog(&user, &self.app_prefs.app_lock);
            }
            Some(crate::restored_lock::Answer::NotNow) => {
                crate::restored_lock::answered(&user);
            }
            None => {}
        }
        let time = ui.input(|i| i.time);
        self.lock
            .show_dialogs(ui.ctx(), Some(&user), &mut self.app_prefs.app_lock, time);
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
        if let Some(crate::app_lock_ui::LockAction::Logout { imported }) =
            self.lock.screen(ui, core.state(), entry.as_ref())
        {
            if let Some(user) = &user {
                if let Some(device) = crate::platform::device::device() {
                    device.set_biometric(user, false);
                }
                std::sync::Arc::make_mut(&mut self.app_prefs.app_lock).remove(user);
            }
            // The other accounts stay, behind their lock.
            self.lock_due = true;
            self.lock_listed = false;
            self.logging_out = user.as_deref().map(zalor_model::UserId::new);
            sign_out(core, imported);
        }
    }

    /// What every frame ends with: hands changed preferences on and records the frame's timing.
    pub(super) fn end_frame(
        &mut self,
        ui: &mut Ui,
        started: Instant,
        lock_wait: std::time::Duration,
    ) {
        if self.app_prefs != self.reported_app_prefs && self.desktop.is_some() {
            // An edit in Settings: show it now, and have the root pass hand it to the app.
            self.prefs_live = true;
            self.apply_app_prefs(ui.ctx());
            ui.ctx().request_repaint_of(ViewportId::ROOT);
        }
        self.prefs.zoom = layout::user_zoom(ui.ctx());
        // The chat views drawn apart from this window are zoomed the same.
        crate::host::HostPrefs::shared().publish_zoom(self.prefs.zoom);
        self.prefs.info_open = self.info_open;
        self.overlays.frame_end();
        self.after_recording_bar(ui.ctx());
        crate::modal::restore_focus(ui.ctx());
        let time = ui.input(|i| i.time);
        self.stats.record(time, started.elapsed(), lock_wait);
        self.stats.show(ui.ctx());
    }
}

impl UiApp {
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

    #[cfg(test)]
    pub(crate) fn set_dialog(&mut self, dialog: Option<Dialog>) {
        self.dialog = dialog;
    }

    #[cfg(test)]
    pub(crate) fn toggle_palette(&mut self) {
        self.palette.toggle();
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
    pub(super) fn signed_out_banners(ui: &mut Ui, core: &mut ModelCore) {
        if core.state().last_error().is_none() && !core.client_gone() {
            return;
        }
        let gone = core.client_gone();
        egui::Panel::top("zalor-login-banners")
            .show_separator_line(false)
            .frame(egui::Frame::new().inner_margin(egui::Margin::same(pad::M)))
            .show(ui, |ui| {
                if banners::show(ui, core.state(), gone) == Some(BannerAction::DismissError) {
                    core.state_mut().dismiss_error();
                }
            });
    }

    pub(super) fn login_screen(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        match self.login.show(ui, core.state(), time_fmt::now()) {
            Some(LoginAction::Account(command)) => self.account_command(core, command),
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

    pub(super) fn banner_action(core: &mut ModelCore, prefs: &mut AppPrefs, action: BannerAction) {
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
            BannerAction::DismissUnshown => core.state_mut().dismiss_unshown(),
            // `banners::show` opens the sheet itself.
            BannerAction::ViewOutbox => {}
            BannerAction::CancelSync => {
                if let Some(c) = core.state_mut().cancel_sync() {
                    core.dispatch(c);
                }
            }
        }
    }

    pub(super) fn dialog_action(core: &mut ModelCore, action: &DialogAction) {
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
            DialogAction::PrivacyLoadBlocked => core.state_mut().request_blocked(),
            DialogAction::PrivacyRetry => core.state_mut().retry_privacy(),
            DialogAction::PrivacyRetryBlocked => core.state_mut().retry_blocked(),
            DialogAction::PrivacySet(key, value) => core.state_mut().set_privacy(*key, *value),
            DialogAction::MediaBox(on) => {
                core.state_mut().organize(|o| {
                    o.media_box_off = !*on;
                    true
                });
                None
            }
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
            // Handled by the caller: the window's own state goes with the account.
            DialogAction::Accounts(_)
            | DialogAction::Backup(_)
            | DialogAction::Export
            | DialogAction::ShowPage(_)
            | DialogAction::Storage(_)
            | DialogAction::CheckUpdates
            | DialogAction::EditProfile
            | DialogAction::ChangeAvatar => None,
        };
        core.dispatch_all(command);
    }

    /// The incoming-call prompt or the in-call bar, while there is a call; without one, the
    /// "group call in progress" banner of the open group.
    pub(super) fn call_bar(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        let call = core.state().call().cloned();
        let action = match call.map(|c| call_bar::shown(core.state(), c)) {
            Some(call) => call_bar::show(
                ui,
                core.state(),
                &call,
                time_fmt::now(),
                self.video.preview(),
            ),
            None => call_bar::ongoing(ui, core.state())
                .or_else(|| call_bar::redial(ui, core.state()))
                .or_else(|| call_bar::outcomes(ui, core.state())),
        };
        let mic_off = core.state().microphone_off();
        let action = action
            .or(mic_off.then(|| call_bar::microphone_off(ui)).flatten())
            .or_else(|| {
                core.state()
                    .volume_offer()
                    .then(|| call_bar::volume_offer(ui))
                    .flatten()
            });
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
        if action == CallAction::OpenTools {
            self.open_call_tools = true;
            return;
        }
        if action == CallAction::PopOut {
            if let Some(call) = core.state().call() {
                self.video.pop_out(call);
            }
            return;
        }
        if action == CallAction::AppSettings {
            if let Some(controls) = crate::calls::call_controls() {
                (controls.app_settings)();
            }
            return;
        }
        if action == CallAction::Snapshot {
            keep_snapshot(self, core);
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
            CallAction::OpenAddMembers
            | CallAction::Snapshot
            | CallAction::OpenTools
            | CallAction::PopOut
            | CallAction::AppSettings => None,
            CallAction::Silence { uid, on } => state.silence_member(uid, on),
            CallAction::RingAgain(user) => state.invite_to_group_call(&[user]),
            CallAction::Volume(turn_up) => state.answer_volume_offer(turn_up),
            CallAction::DismissOutcomes => {
                state.dismiss_member_outcomes();
                None
            }
            CallAction::CallAgain => state.call_again(),
            CallAction::LeaveVoiceMessage | CallAction::DismissCallAgain => {
                state.dismiss_redial();
                None
            }
        });
    }

    /// The call's panel, push to talk, warnings, and the pause of a shared screen while
    /// something private is on screen.
    pub(super) fn call_tools(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        if std::mem::take(&mut self.open_call_tools) {
            crate::calls::call_tools::request(ctx);
        }
        let private = self.lock.is_locked()
            || crate::app_lock_ui::is_locked()
            || core
                .state()
                .active()
                .is_some_and(|c| core.state().is_hidden(c))
            || crate::calls::call_tools::private_drawn(ctx);
        let private = private && self.video.shares_us();
        self.protect_window(ctx, core, private);
        if core.state().call().is_none() {
            self.video.forget_tile_widths();
        }
        let minimized = ctx.input(|i| i.viewport().minimized == Some(true));
        core.video().set_unseen(minimized && !self.video.popped());
        self.call_tools.show(ctx, core, time_fmt::now(), private);
        let widths = self.video.take_tile_widths();
        if let Some(widths) = widths {
            core.dispatch(Command::Call(zalor_model::CallCommand::TileWidths(widths)));
        }
    }

    /// Where the system can leave our window out of pictures of the screen, ask it to while
    /// something private is in a shared picture.
    fn protect_window(&mut self, ctx: &egui::Context, core: &ModelCore, private: bool) {
        let protect = private && core.state().call().is_some_and(|c| c.sharing);
        if protect != self.content_protected {
            self.content_protected = protect;
            ctx.send_viewport_cmd(egui::ViewportCommand::ContentProtected(protect));
        }
    }

    #[cfg(test)]
    pub(crate) fn run_call_tools_locked(&mut self, ctx: &egui::Context) {
        let model = self.model().clone();
        self.call_tools_locked(ctx, &mut model.lock());
    }

    /// While the app is locked no call tool is drawn: nobody talks by a held key, and a shared
    /// screen that shows us is paused.
    pub(super) fn call_tools_locked(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        let private = self.video.shares_us();
        self.protect_window(ctx, core, private);
        core.call_intent(|state| state.set_talking(false));
        core.video().set_unseen(!self.video.popped());
        if core.state().call().is_some_and(|c| c.sharing) {
            core.call_intent(|state| state.set_share_paused(private));
        }
    }

    /// The video call's stage over the whole content area. Returns whether it was drawn.
    pub(super) fn video_stage(&mut self, ui: &mut Ui, core: &mut ModelCore) -> bool {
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

    /// In picture in picture a running call is all there is to draw.
    pub(super) fn picture_in_picture(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        // The small window shows the pictures: they are decoded, whatever came before.
        core.video().set_unseen(false);
        let Some(call) = core.state().call().cloned() else {
            // A floating video, or a call that ended and whose window is about to go: chats
            // never float over other apps.
            #[cfg(not(target_arch = "wasm32"))]
            crate::video_viewer::float::draw_floating(ui, core.state());
            return;
        };
        self.video.sync(ui.ctx(), Some(&call), core.video());
        // It floats over other apps and the recent ones: a locked app and a hidden chat show
        // neither who nor their picture there.
        let private = self.picture_private(core.state(), &call.conv);
        let call = call_bar::shown(core.state(), call);
        self.video
            .show_picture_in_picture(ui, &call, time_fmt::now(), private);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(500));
    }

    /// Whether picture in picture, which opens by itself, keeps the call's picture to itself.
    pub(super) fn picture_private(&self, state: &State, conv: &ConvId) -> bool {
        self.lock.is_locked() || crate::app_lock_ui::is_locked() || state.is_hidden(conv)
    }

    /// The call's own small window, while it is popped out.
    pub(super) fn call_window(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        let Some(call) = core.state().call().cloned() else {
            return;
        };
        let hidden = core.state().is_hidden(&call.conv);
        let call = call_bar::shown(core.state(), call);
        match self.video.show_pop_out(ctx, &call, time_fmt::now(), hidden) {
            PopOut::Stay => {}
            PopOut::Do(action) => self.call_action(core, action),
            PopOut::Close => {
                let (effects, _) = self.lifecycle.request(ShellRequest::Show);
                self.apply_effects(ctx, effects);
            }
        }
    }

    /// The small window outlives a main window closed to the tray: nothing else would show the
    /// call. A locked app shows none, as with a window.
    pub(super) fn call_window_from_tray(&mut self, ctx: &egui::Context) {
        if !self.video.popped() || self.lock.is_locked() {
            return;
        }
        let model = self.model.clone();
        let mut core = model.lock();
        let call = core.state().call().cloned();
        self.video.sync(ctx, call.as_ref(), core.video());
        if self.video.popped() {
            self.call_window(ctx, &mut core);
            // The duration counts on.
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    /// What the image viewer's buttons ask for.
    pub(super) fn viewer_action(
        &mut self,
        action: image_viewer::ViewerAction,
        core: &mut ModelCore,
    ) {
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
            ViewerAction::DragOut { url, name } => {
                let command = self.file_jobs.request(
                    core.state_mut(),
                    &url,
                    &name,
                    crate::files::FileAction::DragOut,
                );
                core.dispatch_all(command);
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
            | ViewerAction::DragOut { .. }
            | ViewerAction::ShowInFolder { .. }
            | ViewerAction::ScanQr { .. }
            | ViewerAction::Edit { .. } => {}
        }
    }

    /// Scrolls to the message a search result named, when it has loaded (and gives up when the
    /// user went elsewhere or it takes more than 15 s). One older than what is loaded is read
    /// from the history on this device.
    pub(super) fn resolve_jump(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        let state = core.state();
        let Some(((conv, msg), asked)) = &self.pending_jump else {
            return;
        };
        let expired = time_fmt::now().millis() - asked.millis() > 15_000;
        if !expired && self.popouts.has(conv) {
            // Its own window makes the jump.
        } else if expired || state.active() != Some(conv) {
            self.pending_jump = None;
        } else if self.conversation.jump_to_message(state, conv, msg) {
            self.pending_jump = None;
            ctx.request_repaint();
        } else {
            let wanted = (conv.clone(), msg.clone());
            // Once the newest page is there: what is asked for goes before its oldest message.
            let loaded = state
                .messages(&wanted.0)
                .is_some_and(|w| !w.is_empty() && !w.is_loading_older());
            if loaded && self.jump_asked.as_ref() != Some(&wanted) {
                let target = zalor_model::HistoryTarget::Message(wanted.1.clone());
                let command = core.state_mut().request_history_at(&wanted.0, target);
                core.dispatch_all(command);
                self.jump_asked = Some(wanted);
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        self.jump_asked = None;
    }

    /// Mutes or unmutes conversations, from the chat list's row menu or the info panel's Mute.
    pub(super) fn apply_mutes(&mut self, requests: Vec<crate::mute::MuteRequest>) {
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

    /// Draws the command palette and goes where it was told to.
    pub(super) fn command_palette(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        use crate::palette::Pick;
        let feature = crate::diagnostics::features::take(ctx);
        if feature.is_some() {
            // It was pressed in the settings, which would cover what it opens.
            self.dialog = None;
        }
        let Some(pick) = feature.or_else(|| self.palette.show(ctx, core.state())) else {
            return;
        };
        ctx.request_repaint();
        match pick {
            Pick::Chat(conv) => {
                self.leave(core, Leave::chat(conv, None, Some(Section::Messages)));
            }
            Pick::Person { user, name, avatar } => {
                let opened = core
                    .state_mut()
                    .open_direct(&user, Some(&name), avatar.as_deref());
                if let Some((conv, commands)) = opened {
                    core.dispatch_all(commands);
                    self.leave(core, Leave::chat(conv, None, Some(Section::Messages)));
                }
            }
            Pick::Action(action) => self.run_shortcut(ctx, core, action),
            Pick::Section(section) => self.leave(core, Leave::Section(section)),
            Pick::Settings(page) => self.dialog = Some(Dialog::Settings(page)),
        }
    }

    /// Whether a shortcut pressed now acts: behind a dialog or a viewer only those that leave
    /// the chat alone do, and the palette's own key, which closes it.
    pub(super) fn shortcut_is_ours(&self, ctx: &egui::Context, action: Action) -> bool {
        if !crate::shortcuts::offered(action, cfg!(target_os = "android")) {
            return false;
        }
        !crate::front::window_covered(ctx)
            || matches!(
                action,
                Action::ShowShortcuts
                    | Action::OpenSettings
                    | Action::LockApp
                    | Action::ToggleSidebar
            )
            || action == Action::CommandPalette && self.palette.is_open()
    }

    /// Carries out a global keyboard shortcut ([`crate::shortcuts`]).
    pub(super) fn run_shortcut(
        &mut self,
        ctx: &egui::Context,
        core: &mut ModelCore,
        action: Action,
    ) {
        // Behind a modal dialog only the help and the settings keys are live.
        if self.dialog.is_some()
            && !matches!(
                action,
                Action::ShowShortcuts
                    | Action::OpenSettings
                    | Action::LockApp
                    | Action::ToggleSidebar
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
            Action::ToggleSidebar => self.prefs.sidebar_collapsed = !self.prefs.sidebar_collapsed,
            Action::CommandPalette => self.palette.toggle(),
            Action::OpenWindow => {
                if let Some(conv) = core.state().active().cloned() {
                    self.pop_out(core, &conv);
                }
            }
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
            Action::CatchUp => self.open_catch_up(core),
            Action::FocusSearch => {
                // The search field is under the page.
                self.catch_up_open = false;
                if self.mode.single_pane() {
                    // The list is the pane that has the search field.
                    core.state_mut().close_conversation();
                }
                self.focus_search();
            }
            Action::FilterUnread | Action::OpenFilters => {
                self.section = Section::Messages;
                (self.noti_open, self.catch_up_open) = (false, false);
                if self.mode.single_pane() {
                    core.state_mut().close_conversation();
                }
                if action == Action::FilterUnread {
                    self.chat_list.toggle_unread_filter();
                } else {
                    self.chat_list.open_filters();
                }
                ctx.request_repaint();
            }
            Action::NextResult | Action::PreviousResult => {
                let by = if action == Action::NextResult { 1 } else { -1 };
                if self.chat_list.step_result(by, core.state()) {
                    self.section = Section::Messages;
                    // The list opens it: on one pane it has to be shown first.
                    if self.mode.single_pane() {
                        core.state_mut().close_conversation();
                    }
                    ctx.request_repaint();
                }
            }
            Action::NewGroup => {
                self.section = Section::Messages;
                // The dialog is drawn with the chat list.
                (self.noti_open, self.catch_up_open) = (false, false);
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
}
