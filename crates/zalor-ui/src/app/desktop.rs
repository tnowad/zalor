//! What goes on beside the drawing: mutes, the tray and desktop requests, launches.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use super::*;

/// What [`UiApp::counted_unread_cached`] last counted, and from what.
pub(crate) struct Counted {
    revision: (u64, u64),
    mutes: std::sync::Arc<crate::mute::MuteList>,
    valid_until: i64,
    total: u32,
    top: std::sync::Arc<[crate::UnreadConv]>,
}

impl UiApp {
    /// Tells the model whether anyone is looking, and the hooks the status if it changed.
    pub(super) fn sync(&mut self) {
        let status = {
            let model = self.model.clone();
            let mut core = model.lock();
            core.set_presence(self.lifecycle.visible(), self.lifecycle.focused());
            // Closed to the tray or locked, no conversation window is drawn: nothing is read.
            if !self.lifecycle.is_open() || self.lock.is_locked() {
                core.set_watched(None);
            }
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
            let (unread, top) = self.counted_unread_cached(&core, now);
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

    /// [`counted_unread`], counted again only when the model or the mutes changed, or a mute
    /// ran out: it walks every chat and copies the names, far too much for every frame.
    fn counted_unread_cached(
        &mut self,
        core: &ModelCore,
        now: i64,
    ) -> (u32, std::sync::Arc<[crate::UnreadConv]>) {
        if let Some(c) = &self.counted
            && c.revision == core.revision()
            && *c.mutes == *self.app_prefs.mutes
            && now < c.valid_until
        {
            return (c.total, c.top.clone());
        }
        let mutes = &self.app_prefs.mutes;
        let (total, top) = counted_unread(core.state(), mutes, now);
        let valid_until = mutes
            .active(now)
            .map(|(_, until)| *until)
            .min()
            .unwrap_or(i64::MAX);
        self.counted = Some(Counted {
            revision: core.revision(),
            mutes: self.app_prefs.mutes.clone(),
            valid_until,
            total,
            top: top.clone(),
        });
        (total, top)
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

    /// Only a hidden window needs it, to tell a restore from a late focus report.
    fn ask_whether_mapped(&mut self, open: bool) {
        if !open {
            self.lifecycle.set_mapped(crate::x11_map::root_mapped());
        }
    }

    /// Runs the desktop side on every root pass: requests from the tray, notifications and other
    /// instances, the root window's close, and the status report.
    pub(super) fn shell_logic(&mut self, ctx: &egui::Context) {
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
            self.ask_whether_mapped(was_open);
            effects.extend(self.lifecycle.observe(focused, minimized));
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
        // The daily summary is of no chat: it opens the page.
        if open
            .as_ref()
            .is_some_and(|c| c.as_str() == crate::catch_up_notice::CATCH_UP_NOTICE)
        {
            open = None;
            let model = self.model.clone();
            self.open_catch_up(&mut model.lock());
        }
        if let Some(conv) = open {
            self.held_open = Some(HeldOpen {
                conv,
                waiting: None,
            });
        }
        // In the tray or minimised no frame may come: what was shown as deleted goes now.
        if !self.lifecycle.visible() && self.gallery.has_pending() {
            let model = self.model.clone();
            self.gallery_closing(ctx, &mut model.lock());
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
        {
            let model = self.model.clone();
            let core = model.lock();
            self.follow_idle(ctx, core.state());
        }
        self.release_unseen_mic();
        self.sync();
        self.sync_title(ctx);
        self.sync_app_prefs(ctx);
    }

    /// Puts the unread count in the window's title, which taskbars and docks show.
    fn sync_title(&mut self, ctx: &egui::Context) {
        let unread = self
            .last_status
            .as_ref()
            .filter(|s| s.signed_in)
            .map_or(0, |s| s.unread);
        if unread == self.titled_unread {
            return;
        }
        self.titled_unread = unread;
        // A hidden root window stays, with its title. A closed document is built anew with it.
        let target = match self.lifecycle.surface() {
            Surface::Document if !self.lifecycle.is_open() => return,
            Surface::Document => document_id(),
            Surface::Root { .. } => ViewportId::ROOT,
        };
        ctx.send_viewport_cmd_to(target, ViewportCommand::Title(self.title()));
    }

    /// The window's title now.
    pub(super) fn title(&self) -> String {
        match self.titled_unread {
            0 => self.window.title.clone(),
            n => format!("({n}) {}", self.window.title),
        }
    }

    /// Opens the conversation a notification asked for, once the chat list has it and the hidden
    /// chats are known: within [`OPEN_WAIT_MS`] of the account being there, and not if the user
    /// has opened something else in the meantime.
    pub(super) fn open_held(&mut self, core: &mut ModelCore) {
        if !matches!(core.state().session(), Session::SignedIn(_))
            || core.state().switching_accounts()
        {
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
        // On a sign-in screen that offers other accounts: whoever is picked there is asked.
        if user.is_none() && !self.app_prefs.app_lock.is_empty() {
            self.lock_due = true;
        }
        if let Some(user) = user
            && self.lock.lock_now(&user, &self.app_prefs.app_lock)
        {
            log::info!("app lock engaged with the screen lock");
        }
    }

    /// A notification button for a conversation: "Mark as read" and the inline reply. Neither
    /// shows the window.
    pub(super) fn conversation_request(&self, request: &ShellRequest) {
        // Normally already applied by `ShellSender::send` (no frame needed); this covers a sender
        // without a model attached.
        crate::shell::apply_conversation_request(&self.model, request, self.lock.is_locked());
    }

    /// A notification button for a call: answer or decline it, if it still rings. Behind the app
    /// lock an answer is only noted ([`Self::answer_pending`]); declining works.
    pub(super) fn call_request(&mut self, request: &ShellRequest) {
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
    pub(super) fn answer_pending(&mut self, core: &mut ModelCore) {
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
}

impl UiApp {
    /// Closes the "Send to..." picker without sending.
    pub(super) fn drop_send_to(&mut self) {
        if let Some(dialog) = self.send_to.take() {
            discard_copies(dialog.files());
        }
    }

    /// A call shortcut's question; "Call" opens the chat and rings.
    fn ask_shortcut_call(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        if let Some(conv) = self
            .call_ask
            .show(ctx, core.state(), &mut self.overlays.asked)
        {
            self.section = Section::Messages;
            self.kept_here = Some((conv.clone(), false));
            self.leave(
                core,
                Leave::chat(conv.clone(), None, Some(Section::Messages)),
            );
            let call = core.state_mut().start_call(&conv);
            core.dispatch_all(call);
            self.shortcut_confirmed();
        }
    }

    /// Carries out what other launches asked for (links, files, desktop actions) now that the
    /// account is signed in, and draws the "Send to..." picker.
    pub(super) fn run_launches(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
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
                LaunchIntent::FindPhone(who) => self.link_ask.push(who),
                LaunchIntent::CallChat(conv) => self.call_ask.ask(conv),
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
                LaunchIntent::Home(crate::home_view::Action::MyDocuments) => {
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
                LaunchIntent::Home(crate::home_view::Action::ScanQr) => {
                    self.leave(core, Leave::Section(Section::Contacts));
                    self.contacts.open_find();
                    // Straight to the camera. Launches wait behind the app lock, so this does.
                    if crate::qr_scan::has_camera() {
                        crate::qr_scan::request_camera(ctx);
                    }
                }
                LaunchIntent::SendFiles(files) => match &mut self.send_to {
                    Some(dialog) => dialog.add_files(files),
                    None => self.send_to = SendToDialog::new(files),
                },
            }
        }
        // One question at a time: after the "Send to..." picker, which would cover it.
        if self.send_to.is_none()
            && let Some(who) = self.link_ask.show(ctx)
        {
            self.section = Section::Contacts;
            self.contacts.find_phone(core, &who);
        }
        self.ask_shortcut_call(ctx, core);
        let (shares, expired) = crate::platform::take_shares(now);
        discard_copies(&expired);
        for mut share in shares {
            // A target from the share sheet may be stale, or hidden since.
            share.target = share
                .target
                .filter(|c| core.state().conversation(c).is_some() && !core.state().is_hidden(c));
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
                self.send_to_chats(core, &targets, &files, text.as_deref());
                if let [conv] = targets.as_slice() {
                    self.section = Section::Messages;
                    let commands = core.state_mut().open_conversation(conv);
                    core.dispatch_all(commands);
                }
            }
        }
    }

    /// What "Send to..." sends: the files and then the text, to each chat once. The commands
    /// are the composer's own, so they wait in the queue like any other.
    pub(super) fn send_to_chats(
        &mut self,
        core: &mut ModelCore,
        targets: &[zalor_model::ConvId],
        files: &[std::path::PathBuf],
        text: Option<&str>,
    ) {
        for conv in targets {
            self.attach.send_paths(core, conv, files.to_vec());
            self.attach.sent.add(conv, files);
            if let Some(text) = text {
                let command = core.state_mut().send_text(conv, text, time_fmt::now());
                core.dispatch_all(command);
            }
        }
    }
}

/// The `files` the "Send to..." picker did not take.
pub(super) fn left_out(
    mut files: Vec<std::path::PathBuf>,
    dialog: Option<&SendToDialog>,
) -> Vec<std::path::PathBuf> {
    files.retain(|f| !dialog.is_some_and(|d| d.files().contains(f)));
    files
}

/// Deletes the private copies among `files`, where the platform makes any.
pub(super) fn discard_copies(files: &[std::path::PathBuf]) {
    if !files.is_empty()
        && let Some(platform) = crate::platform::get()
    {
        platform.discard(files);
    }
}

/// The unread count the tray and the launcher badge show, and the most recent conversations
/// behind it. Muted conversations are left out (docs/settings.md) unless they hold a mention.
pub(crate) fn counted_unread(
    state: &State,
    mutes: &crate::mute::MuteList,
    now_ms: i64,
) -> (u32, std::sync::Arc<[crate::UnreadConv]>) {
    counted_unread_with(state, mutes, now_ms, |conv| state.has_mention(conv))
}

pub(super) fn counted_unread_with(
    state: &State,
    mutes: &crate::mute::MuteList,
    now_ms: i64,
    has_mention: impl Fn(&ConvId) -> bool,
) -> (u32, std::sync::Arc<[crate::UnreadConv]>) {
    let mut total = 0u32;
    let mut convs = Vec::new();
    // A hidden, archived or snoozed chat is neither counted nor named.
    for c in state.conversations().filter(|c| state.counts_unread(&c.id)) {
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

/// Puts the peer's current video picture into the message box of the call's chat.
pub(super) fn keep_snapshot(app: &mut UiApp, core: &mut ModelCore) {
    let Some(conv) = core.state().call().map(|c| c.conv.clone()) else {
        return;
    };
    let Some(picture) = core.video().latest(zalor_model::VideoSource::Remote).1 else {
        return;
    };
    let size = [picture.width as usize, picture.height as usize];
    let image = egui::ColorImage::from_rgba_unmultiplied(size, &picture.rgba);
    match app.popouts.composer_of(&conv) {
        Some(composer) => composer.add_picture(&conv, image),
        None => app.conversation.composer_mut().add_picture(&conv, image),
    }
    app.attach
        .say(crate::i18n::t("callline.snapshot_kept").to_owned());
}
