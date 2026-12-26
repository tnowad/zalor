//! The signed-in window: the rail, the columns and the pane of each section.
#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use super::*;
use crate::tokens::pad;
use zalor_model::writing::WritingOp;

impl UiApp {
    #[expect(clippy::too_many_lines, reason = "the screen's sections in one place")]
    pub(super) fn main_screen(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        self.resolve_jump(ui.ctx(), core);
        let p = theme::palette(ui);
        let mode = LayoutMode::for_width(ui.max_rect().width());
        self.mode = mode;
        for action in crate::shortcuts::poll(ui.ctx()) {
            if !self.shortcut_is_ours(ui.ctx(), action) {
                continue;
            }
            self.run_shortcut(&ui.ctx().clone(), core, action);
        }
        self.command_palette(ui.ctx(), core);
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
            && call_bar::show_problem(ui.ctx(), problem)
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
                Section::Gallery => self.gallery_section(ui, core),
            }
            if let Some(call) = core
                .state()
                .call()
                .filter(|c| VideoView::staged(c) && c.phase != zalor_model::CallPhase::Incoming)
                .filter(|_| !self.video.popped())
            {
                let call = call_bar::shown(core.state(), call.clone());
                self.video.show_mini(ui.ctx(), &call, time_fmt::now());
            }
        }
        self.call_window(ui.ctx(), core);
        if self.dialog.is_some()
            && let Some(desktop) = &mut self.desktop
        {
            self.backup_status = desktop.hooks.backup_status();
            self.storage_status = desktop.hooks.storage_status();
            // Another account's scan lists its files and could delete them.
            let account = core.state().account().map(|a| a.user_id.as_str());
            if !self.storage_status.account.is_empty()
                && account != Some(self.storage_status.account.as_str())
            {
                self.storage_status.report = None;
                self.storage_status.outcome = None;
            }
            if matches!(
                self.storage_status.outcome,
                Some(
                    crate::StorageOutcome::HistoryInUse
                        | crate::StorageOutcome::Failed {
                            job: crate::StorageJobKind::History,
                            ..
                        }
                )
            ) {
                core.state_mut().find_again();
            }
            self.desktop_info = desktop.hooks.desktop_info();
        }
        if let Some(desktop) = &mut self.desktop {
            let private = core.state().active().filter(|c| core.state().is_hidden(c));
            crate::speech_ui::sync(ui.ctx(), desktop.hooks.as_mut(), private);
        }
        if matches!(self.dialog, Some(Dialog::Settings(_))) {
            self.settings_page.ownerless.found = self.ownerless(self.backup_status.unowned_history);
        }
        if !matches!(self.dialog, Some(Dialog::Settings(_))) {
            self.settings_page.moving = crate::move_ui::Page::default();
        }
        self.remove_account_prompt(ui.ctx(), core);
        self.add_account_prompt(ui.ctx(), core);
        let mut extra = DialogContext {
            prefs: &mut self.app_prefs,
            backup: &self.backup_status,
            storage: &self.storage_status,
            page: &mut self.settings_page,
            video: core.video(),
            desktop: &self.desktop_info,
        };
        for action in dialogs::show(ui.ctx(), &mut self.dialog, core.state(), &mut extra) {
            if matches!(action, DialogAction::Export) {
                self.dialog = None;
                #[cfg(not(target_arch = "wasm32"))]
                self.export.open(None);
            } else if let DialogAction::Accounts(command) = action {
                self.account_command(core, command);
            } else if let DialogAction::Backup(request) = action {
                if let Some(desktop) = &mut self.desktop {
                    let account = core
                        .state()
                        .account()
                        .map(|a| a.user_id.as_str().to_owned());
                    desktop.hooks.backup_request(request, account);
                    self.backup_status.busy = true;
                    self.backup_status.outcome = None;
                }
            } else if action == DialogAction::CheckUpdates {
                if let Some(desktop) = &mut self.desktop {
                    desktop.hooks.check_for_updates();
                }
            } else if let DialogAction::Storage(job) = action {
                // What goes with the history goes from the photo search too.
                if matches!(
                    job,
                    crate::StorageJob::ClearHistory | crate::StorageJob::ClearConversations { .. }
                ) {
                    core.state_mut().forget_photo_texts();
                    // Nothing waiting or being read may bring words back.
                    crate::ocr::index::forget(ui.ctx(), core.state());
                }
                let account = core
                    .state()
                    .account()
                    .map(|a| a.user_id.as_str().to_owned());
                if let (Some(desktop), Some(account)) = (&mut self.desktop, account) {
                    if job == crate::StorageJob::ClearHistory {
                        // Saved (and dropped from the model) before the files are deleted.
                        let now = crate::time_fmt::now();
                        let forget = core.state_mut().writing_op(WritingOp::ForgetHistory, now);
                        core.dispatch_all(forget);
                    }
                    if job == crate::StorageJob::ClearOtherAccounts {
                        // Out of the settings before the files go, so no save brings them back.
                        self.app_prefs.forget_other_accounts();
                        desktop.hooks.app_prefs_changed(&self.app_prefs);
                        self.reported_app_prefs = self.app_prefs.clone();
                    }
                    if matches!(job, crate::StorageJob::ClearHistory) {
                        // What the search found in it leaves the screen with it.
                        let now = chrono::Local::now().timestamp_millis();
                        core.state_mut().forget_found(zalor_model::Timestamp(now));
                    }
                    // Recorded beside whatever else is running.
                    let limits = matches!(job, crate::StorageJob::HistoryLimits(_));
                    desktop
                        .hooks
                        .storage_request(crate::StorageRequest { account, job });
                    if !limits {
                        self.storage_status.busy = true;
                        self.storage_status.outcome = None;
                    }
                }
            } else if action == DialogAction::Logout {
                self.asking_logout = true;
                self.logout_imported = false;
            } else {
                Self::dialog_action(core, &action);
            }
        }
        let in_call = core.state().call().is_some();
        if let Some(on) = self.settings_page.calls.test.end_frame(in_call) {
            core.dispatch(Command::Call(zalor_model::CallCommand::TestCamera { on }));
        }
        match self.settings_page.ownerless.request.take() {
            Some(ownerless::Request::Claim) => self.claim_ownerless(),
            Some(ownerless::Request::Delete) => self.delete_ownerless(),
            None => {}
        }
        self.ask_ownerless(ui.ctx(), core.state());
        if let Some((url, name)) =
            self.open_gate
                .show(ui.ctx(), &mut self.app_prefs.files, core.state())
        {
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
        if let Some((conv, uids)) = self.admin.take_forward() {
            self.conversation.open_forward_many(conv, uids);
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
        #[cfg(not(target_arch = "wasm32"))]
        self.export.show(&ctx, core, &self.app_prefs.files);
        self.vanish.show(&ctx, core);
        self.my_profile.show(&ctx, core);
        let user = core
            .state()
            .account()
            .map(|a| a.user_id.as_str().to_owned());
        let time = ctx.input(|i| i.time);
        let had_lock = user
            .as_deref()
            .is_some_and(|u| self.app_prefs.app_lock.get(u).is_some());
        self.lock
            .show_dialogs(&ctx, user.as_deref(), &mut self.app_prefs.app_lock, time);
        core.set_quiet_hours(self.app_prefs.notify.dnd);
        self.after_lock_dialogs(core, user.as_deref(), had_lock);
        self.todo.dialogs(&ctx, core);
        self.pin_gate(&ctx, core);
        self.auto_reply.show(&ctx, core);
        if let Some(conv) = crate::busy_ui::show(&ctx, core) {
            let commands = core.state_mut().open_conversation(&conv);
            core.dispatch_all(commands);
            self.section = Section::Messages;
        }
        self.tools_ui.show(&ctx, core);
        self.call_history_ui(&ctx, core);
        self.translate_ui.show(&ctx, core, &mut self.app_prefs);
        crate::backdrop_ui::show(&ctx, &mut self.app_prefs);
        crate::snooze::show(&ctx, core);
        self.chat_list.settle_held(&ctx, core);
        self.catch_up.drive(&ctx, core, self.catch_up_open);
        core.follow_mutes(&self.app_prefs.mutes, &self.app_prefs.mute_exceptions);
        if let Some((conv, msg)) = self.collections.show(&ctx, core) {
            self.leave(core, Leave::chat(conv, Some(msg), None));
        }
        self.maintenance_ui
            .show(&ctx, core.state(), time_fmt::now());
        // Last: it also opens from Settings and from a chat's notice, and lies over them.
        if let Some(command) = crate::e2ee_setup_ui::dialog(&ctx, core.state()) {
            let command = core.state_mut().start_e2ee_setup(command);
            core.dispatch_all(command);
        }
    }

    /// The left column's frame: `list_bg`, an 8 px margin.
    fn list_frame(ui: &Ui) -> egui::Frame {
        egui::Frame::new()
            .fill(theme::palette(ui).list_bg)
            .inner_margin(egui::Margin::symmetric(pad::M, pad::L))
    }

    fn open_tool(&mut self, ctx: &egui::Context, core: &mut ModelCore, tool: crate::rail::Tool) {
        match tool {
            crate::rail::Tool::QuickMessages => self.tools_ui.open_quick_messages(core),
            crate::rail::Tool::AutoReply => crate::autoreply_ui::request(ctx),
            crate::rail::Tool::CallHistory => self.call_history.open(),
            crate::rail::Tool::LockNow => {
                self.run_shortcut(ctx, core, crate::shortcuts::Action::LockApp);
            }
            crate::rail::Tool::Labels => {
                // The label dialog is drawn with the chat list.
                self.section = Section::Messages;
                self.noti_open = false;
                self.catch_up_open = false;
                self.chat_list.open_labels();
            }
        }
    }

    fn call_history_ui(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        use crate::calls::history::HistoryAction;
        let Some(action) = self.call_history.show(ctx, core.state()) else {
            return;
        };
        let (conv, video) = match action {
            HistoryAction::Open(conv) => (conv, None),
            HistoryAction::CallBack { conv, video } => (conv, Some(video)),
        };
        self.dialog = None;
        self.leave(
            core,
            Leave::chat(conv.clone(), None, Some(Section::Messages)),
        );
        let call = match video {
            Some(true) => core.state_mut().start_video_call(&conv),
            Some(false) => core.state_mut().start_call(&conv),
            None => None,
        };
        core.dispatch_all(call);
    }

    /// Banners and the chat list (the left column, or the whole window in narrow mode).
    fn chat_list_pane(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        if self.section == Section::Starred {
            self.starred_pane(ui, core);
            return;
        }
        if self.catch_up_open {
            self.catch_up_pane(ui, core);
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
            self.catch_up_open = false;
        }
    }

    #[cfg(test)]
    pub(crate) fn list_header_rect(&self) -> egui::Rect {
        self.chat_list.header_rect()
    }

    /// Shows "Catch up" where it can be seen: a phone's open chat and a folded sidebar give way.
    pub(super) fn open_catch_up(&mut self, core: &mut ModelCore) {
        let single = self.mode.single_pane();
        if single && self.asks_before_leaving(Leave::Shortcut(Action::CatchUp)) {
            return;
        }
        if single {
            core.state_mut().close_conversation();
        }
        self.section = Section::Messages;
        self.noti_open = false;
        self.catch_up_open = true;
        self.prefs.sidebar_collapsed = false;
    }

    /// "Catch up", in the chat list's place: a line opens its chat at the message.
    fn catch_up_pane(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        use crate::catch_up::CatchUpAction;
        match self.catch_up.show(ui, core, &self.app_prefs.mutes) {
            Some(CatchUpAction::Back) => self.catch_up_open = false,
            Some(CatchUpAction::Open(conv, msg)) => {
                self.leave(core, Leave::chat(conv, msg, None));
            }
            None => {}
        }
    }

    /// The notification center, in the chat list's place: a click opens the chat and scrolls to
    /// the message ([`Self::resolve_jump`] waits for it to load).
    fn noti_pane(&mut self, ui: &mut Ui, core: &mut ModelCore) {
        for action in self.noti.show(ui, core.state(), time_fmt::now()) {
            match action {
                NotiAction::Back => self.noti_open = false,
                NotiAction::Writing(op) => {
                    let commands = core.state_mut().writing_op(*op, time_fmt::now());
                    core.dispatch_all(commands);
                    core.reschedule();
                }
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
        if self.todo.take_catch_up() {
            self.open_catch_up(core);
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
                StarAction::Collections => self.collections.open(),
                StarAction::Collect(item) => self.collections.add(*item),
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
        if let Some(conv) = self.chat_list.take_window_wanted() {
            self.pop_out(core, &conv);
        }
        if let Some(page) = self.chat_list.take_open_settings() {
            self.dialog = Some(Dialog::Settings(page));
        }
        if let Some(phone) = self.chat_list.take_find_phone() {
            self.contacts.find_phone(core, &phone);
            self.section = Section::Contacts;
        }
        if self.chat_list.take_catch_up_open() {
            self.open_catch_up(core);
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
        let mut range = layout::list_range(mode, ui.max_rect().width());
        // Over a hinge the panes meet at it.
        if let Some(fold) = layout::fold(ui.ctx()) {
            let at = range.clamp(fold - crate::rail::WIDTH);
            range = egui::Rangef::point(at);
        }
        egui::Panel::left(id.to_owned())
            .resizable(true)
            .default_size(self.prefs.chat_list_width.clamp(range.min, range.max))
            .size_range(range)
            .frame(Self::list_frame(ui))
    }

    /// Remembers the left column's width, unless the user is still dragging it.
    fn note_column_width(&mut self, ui: &Ui, width: f32) {
        if layout::fold(ui.ctx()).is_none()
            && !ui.input(|i| i.pointer.any_down())
            && (width - self.prefs.chat_list_width).abs() >= 1.0
        {
            self.prefs.chat_list_width = width.round();
        }
    }

    fn messages_section(&mut self, ui: &mut Ui, core: &mut ModelCore, mode: LayoutMode) {
        crate::presence::tick(ui.ctx(), core);
        self.keep_popouts_apart(core);
        let active = core.state().active().cloned();
        if mode.single_pane() {
            // One pane: the list, or the open conversation with a back button.
            match active {
                None => {
                    egui::CentralPanel::default()
                        .frame(Self::list_frame(ui))
                        .show(ui, |ui| self.chat_list_pane(ui, core));
                }
                Some(conv) => self.conversation_pane(ui, core, &conv, mode, false),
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
                Some(conv) => self.conversation_pane(ui, core, &conv, mode, false),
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
        crate::composer::outbox_without_chat(ui, core);
        let mutes = self.info.take_mutes();
        self.apply_mutes(mutes);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(conv) = self.info.take_export() {
            self.info_drawer = false;
            self.export.open(Some(conv));
        }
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
    pub(super) fn conversation_pane(
        &mut self,
        ui: &mut Ui,
        core: &mut ModelCore,
        conv: &ConvId,
        mode: LayoutMode,
        popout: bool,
    ) {
        crate::voice::set_drawing(ui.ctx(), conv);
        // A window of its own has the conversation alone: no info panel, nowhere to go back to.
        let docked = !popout && mode.info_docked() && self.info_open;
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
            back: !popout && mode.single_pane(),
            compact: mode.single_pane(),
            search_open: false,
            alone: popout,
        };
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::palette(ui).surface))
            .show(ui, |ui| {
                self.attach.show(ui, core, conv);
                for action in self.conversation.show(ui, core.state(), conv, chrome) {
                    if crate::host::on_surface(ui.ctx())
                        && let Some(want) = super::handoff::needs_window(&action, conv)
                    {
                        self.surface_want = Some(want);
                        continue;
                    }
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
                        ConversationAction::Log(LogAction::LoadGap(uid)) => {
                            let state = core.state_mut();
                            state
                                .history_gaps(conv)
                                .into_iter()
                                .find(|gap| gap.0 == uid)
                                .and_then(|gap| state.request_gap(conv, &gap.1))
                        }
                        ConversationAction::SearchHistory { query, filter } => Some(
                            core.state_mut()
                                .request_history_search(conv, &query, &filter),
                        ),
                        ConversationAction::LoadHistoryAt(target) => {
                            core.state_mut().request_history_at(conv, target)
                        }
                        ConversationAction::Log(LogAction::Retry(local_id)) => {
                            core.state_mut().retry_send(conv, local_id)
                        }
                        ConversationAction::Log(LogAction::React { uid, emoji }) => {
                            core.state_mut().react(conv, uid, emoji.as_deref())
                        }
                        ConversationAction::Log(LogAction::SetPinned { uid, pin }) => {
                            core.state_mut().set_pinned(conv, uid, pin)
                        }
                        // Local only: the star is kept in the chat cache, nothing is sent.
                        ConversationAction::Log(LogAction::SetStarred { uid, star }) => {
                            core.state_mut()
                                .set_starred(conv, uid, star, time_fmt::now());
                            None
                        }
                        ConversationAction::Log(LogAction::Collect(uid)) => {
                            if let Some(item) = core.state().collectable(conv, uid, time_fmt::now())
                            {
                                self.collections.add(item);
                            }
                            None
                        }
                        ConversationAction::Log(LogAction::VoiceToText(url)) => {
                            core.state_mut().request_voice_text(conv, &url)
                        }
                        ConversationAction::Log(LogAction::SaveToMyDocs(uid)) => {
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
                        ConversationAction::RemindAt { uid, at } => {
                            let now = crate::time_fmt::now();
                            let offset = crate::time_fmt::offset_at(at);
                            core.state_mut()
                                .add_message_reminder(conv, uid, at, offset, now);
                            core.reschedule();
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
                        // The player is the main window's: there is none on a surface.
                        ConversationAction::Log(LogAction::PlayVideo { .. })
                            if crate::host::on_surface(ui.ctx()) =>
                        {
                            None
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
    pub(super) fn enter_cloud(&mut self, core: &mut ModelCore) {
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
                .frame(egui::Frame::new().fill(fill).inner_margin(pad::S))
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
