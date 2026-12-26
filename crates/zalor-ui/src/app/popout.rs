//! Conversations in windows of their own (desktop; egui draws them inside the main window where
//! it has no windows to give). A conversation is in one place at a time: asking for it in the
//! main window brings its own window forward instead.
//!
//! The privacy rules are the main window's: locking the app, signing out or another account
//! closes them all, hiding a chat closes its window, and a hidden chat does not get one.

#![allow(clippy::wildcard_imports, reason = "one module kept in several files")]

use crate::composer::Composer;
use crate::contacts::ContactsAction;
use crate::host::handoff::Want;
use egui::text_edit::TextEditState;
use egui::{Context, Key, Modifiers, Ui, ViewportBuilder, ViewportCommand, ViewportId};

use super::leave::Leave;
use super::*;
use zalor_model::SurfaceId;

#[derive(Default)]
pub(crate) struct Popouts {
    windows: Vec<Popout>,
    /// One of the windows had the keyboard in this pass.
    focused: bool,
    /// The dialogs and overlays the main window showed at the end of the last pass.
    overlays: Vec<egui::LayerId>,
}

struct Popout {
    conv: ConvId,
    view: ConversationView,
    attach: AttachUi,
    /// The cursor and undo history of its message box. The box has one id in every window, so
    /// they are swapped in while it draws: one chat's text must not be undone into another's.
    edit: Option<TextEditState>,
    /// Asked for again: bring the window forward.
    raise: bool,
}

fn viewport_id(conv: &ConvId) -> ViewportId {
    ViewportId::from_hash_of(("zalor-chat-window", conv.as_str()))
}

impl Popouts {
    /// Whether a voice message is being spoken in one of the windows.
    pub(super) fn mic_live(&self) -> bool {
        self.windows.iter().any(|w| w.view.composer().mic_live())
    }

    /// Gives `conv` a window, or brings the one it has forward. What is typed for it and not
    /// sent moves there from `main`.
    pub fn open(&mut self, conv: &ConvId, main: &mut ConversationView, attach: &AttachUi) {
        if let Some(window) = self.windows.iter_mut().find(|w| w.conv == *conv) {
            window.raise = true;
            return;
        }
        let mut view = ConversationView::default();
        main.composer_mut().move_draft(view.composer_mut(), conv);
        self.windows.push(Popout {
            conv: conv.clone(),
            view,
            attach: attach.for_window(),
            edit: None,
            raise: false,
        });
    }

    /// The message box of `conv`'s own window, if it has one.
    pub fn composer_of(&mut self, conv: &ConvId) -> Option<&mut Composer> {
        let window = self.windows.iter_mut().find(|w| w.conv == *conv)?;
        Some(window.view.composer_mut())
    }

    pub fn has(&self, conv: &ConvId) -> bool {
        self.windows.iter().any(|w| w.conv == *conv)
    }

    /// Closes every window; what was typed in them is saved and goes back to `main`.
    pub fn close_all(&mut self, main: &mut ConversationView, core: &mut ModelCore) {
        for mut window in self.windows.drain(..) {
            hand_back(&mut window, main, core);
        }
    }

    /// Call at the end of each pass of the main window: a dialog or overlay that came up there
    /// while the user was in one of these windows would be out of sight, so the main window
    /// comes forward.
    pub fn show_main_for_dialogs(&mut self, ctx: &Context) {
        if self.windows.is_empty() {
            self.overlays.clear();
            return;
        }
        let overlays: Vec<egui::LayerId> = ctx.memory(|m| {
            m.areas()
                .visible_layer_ids()
                .into_iter()
                .filter(|l| matches!(l.order, egui::Order::Middle | egui::Order::Foreground))
                .collect()
        });
        if self.focused && overlays.iter().any(|l| !self.overlays.contains(l)) {
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            // Wayland lets no window take the focus: this marks it as wanting attention.
            ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
        }
        self.overlays = overlays;
    }

    #[cfg(test)]
    pub fn set_focused(&mut self) {
        self.focused = true;
    }

    #[cfg(test)]
    pub fn open_convs(&self) -> Vec<&ConvId> {
        self.windows.iter().map(|w| &w.conv).collect()
    }
}

/// What a window that goes away had typed: saved at once, since `main` only saves the input of
/// the chat it shows, and kept there. Nothing is kept of a chat that is gone.
fn hand_back(window: &mut Popout, main: &mut ConversationView, core: &mut ModelCore) {
    if core.state().conversation(&window.conv).is_none() {
        return;
    }
    let composer = window.view.composer_mut();
    let command = composer.save_now(&window.conv, core.state_mut());
    composer.move_draft(main.composer_mut(), &window.conv);
    core.dispatch_all(command);
}

/// Whether the keys of this frame ask to close the window. While `typing`, Ctrl+W is left to
/// the input, which deletes a word with it.
fn close_key(input: &mut egui::InputState, typing: bool) -> bool {
    let deletes_word = typing
        && input.events.iter().any(|e| {
            matches!(e, egui::Event::Key { key: Key::W, pressed: true, modifiers, .. }
                if modifiers.ctrl)
        });
    !deletes_word && input.consume_key(Modifiers::COMMAND, Key::W)
}

/// Closing a window whose message box is recording would throw the recording away: it asks
/// first, and the window stays.
fn holds_recording(view: &mut ConversationView) -> bool {
    let recording = view.composer().has_recording();
    if recording {
        view.composer_mut().ask_discard_recording();
    }
    recording
}

impl UiApp {
    /// Whether `conv` may have a window of its own now.
    fn may_pop_out(state: &State, conv: &ConvId) -> bool {
        // The web has one window; Android has more on a large screen only.
        (cfg!(not(any(target_arch = "wasm32", target_os = "android")))
            || crate::host::windows::offered())
            && !state.is_hidden(conv)
            && !state.hidden_withheld()
            && state.conversation(conv).is_some()
    }

    /// Moves `conv` into a window of its own. A hidden chat stays in the main window, behind
    /// its PIN.
    pub(crate) fn pop_out(&mut self, core: &mut ModelCore, conv: &ConvId) {
        if !Self::may_pop_out(core.state(), conv) {
            return;
        }
        // A recording stays where it is being made: ask about it first.
        if core.state().active() == Some(conv) && self.conversation.composer().has_recording() {
            self.conversation.composer_mut().ask_discard_recording();
            return;
        }
        // Android's is a window of the system's, which draws the chat itself.
        if crate::host::windows::offered() {
            if let zalor_model::Session::SignedIn(account) = core.state().session() {
                let opened = crate::host::windows::open(account.user_id.as_str(), conv);
                if opened && core.state().active() == Some(conv) {
                    core.state_mut().close_conversation();
                }
            }
            return;
        }
        // Its history, as opening it here would ask for it. The main window then keeps what it
        // showed, unless that was this chat.
        let before = core.state().active().filter(|c| *c != conv).cloned();
        let commands = core.state_mut().open_conversation(conv);
        core.dispatch_all(commands);
        core.state_mut().swap_active(before);
        self.popouts
            .open(conv, &mut self.conversation, &self.attach);
    }

    /// A conversation with a window of its own that was opened in the main one (the list, a
    /// notification, the palette): its window comes forward instead.
    pub(crate) fn keep_popouts_apart(&mut self, core: &mut ModelCore) {
        // A chat handed to the app stays in it until the user leaves it there, so that
        // whatever it was handed for, a question or a sync, is done where it was asked.
        if let Some((conv, arrived)) = &mut self.kept_here {
            if core.state().active() == Some(conv) {
                *arrived = true;
            } else if *arrived
                // Refused, or a question on the way there was cancelled: nothing opens it now.
                || !self
                    .leaving
                    .iter()
                    .chain(&self.gated)
                    .any(|to| matches!(to, Leave::Chat { conv: of, .. } if of == conv))
            {
                self.kept_here = None;
            }
        }
        // A chat window of Android's: the same, it has the chat's one message box.
        if let Some(conv) = core.state().active().cloned()
            && self
                .kept_here
                .as_ref()
                .is_none_or(|(kept, _)| *kept != conv)
            && let zalor_model::Session::SignedIn(account) = core.state().session()
            && crate::host::windows::has(account.user_id.as_str(), &conv)
            && crate::host::windows::open(account.user_id.as_str(), &conv)
        {
            core.state_mut().close_conversation();
        }
        if let Some(conv) = core.state().active().cloned()
            && self.popouts.has(&conv)
        {
            core.state_mut().close_conversation();
            self.popouts
                .open(&conv, &mut self.conversation, &self.attach);
        }
    }

    /// Draws the windows. The one with the keyboard is the conversation being read.
    pub(super) fn show_popouts(&mut self, ctx: &Context, core: &mut ModelCore) {
        // A chat that was hidden or removed loses its window.
        let (kept, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut self.popouts.windows)
            .into_iter()
            .partition(|w| Self::may_pop_out(core.state(), &w.conv));
        self.popouts.windows = kept;
        for mut window in gone {
            hand_back(&mut window, &mut self.conversation, core);
        }
        let mut watched = None;
        let mut windows = std::mem::take(&mut self.popouts.windows);
        windows.retain_mut(|window| {
            let conv = window.conv.clone();
            let name = core
                .state()
                .conversation(&conv)
                .map_or_else(String::new, |c| zalor_model::storage::system_text(&c.name));
            let id = viewport_id(&conv);
            let builder = ViewportBuilder::default()
                .with_title(name)
                .with_app_id(&self.window.app_id)
                .with_inner_size([520.0, 680.0])
                .with_min_inner_size(layout::MIN_WINDOW);
            if std::mem::take(&mut window.raise) {
                ctx.send_viewport_cmd_to(id, ViewportCommand::Focus);
            }
            // The pane draws the app's own view: lend it this window's.
            window.attach.adopt(&self.attach);
            let input = crate::composer::input_id();
            let main_edit = TextEditState::load(ctx, input);
            window.edit.take().unwrap_or_default().store(ctx, input);
            std::mem::swap(&mut self.conversation, &mut window.view);
            std::mem::swap(&mut self.attach, &mut window.attach);
            let mut keep = true;
            ctx.show_viewport_immediate(id, builder, |ui, class| {
                let typing = ui.memory(|m| m.has_focus(input))
                    && !self.conversation.composer().typed(&conv).is_empty();
                let (close, focused) = ui.input_mut(|i| {
                    let viewport = i.viewport();
                    let (asked, focused) = (viewport.close_requested(), viewport.focused);
                    // Embedded, the input is the main window's: its keys are not ours.
                    let own = class != egui::ViewportClass::EmbeddedWindow;
                    let close = own && (asked || close_key(i, typing));
                    (close, own && focused == Some(true))
                });
                keep = !close;
                if focused {
                    watched = Some(conv.clone());
                }
                if class == egui::ViewportClass::EmbeddedWindow {
                    ui.set_min_size(egui::vec2(360.0, 480.0));
                }
                self.popout_body(ui, core, &conv);
            });
            std::mem::swap(&mut self.conversation, &mut window.view);
            std::mem::swap(&mut self.attach, &mut window.attach);
            self.attach.adopt(&window.attach);
            window.edit = TextEditState::load(ctx, input);
            main_edit.unwrap_or_default().store(ctx, input);
            let keep = keep || holds_recording(&mut window.view);
            if !keep {
                hand_back(window, &mut self.conversation, core);
            }
            keep
        });
        self.popouts.windows = windows;
        self.popouts.focused = watched.is_some();
        core.set_watched(watched);
        let apart = self
            .popouts
            .windows
            .iter()
            .map(|w| w.conv.clone())
            .collect();
        core.state_mut().set_shown_apart(SurfaceId::POPOUTS, apart);
    }

    /// Takes `conv`'s message box for `by` if it may, and lets go of the copies of boxes that
    /// others write in now, before anything of them is saved. `in_front`: the user is at it.
    pub(crate) fn hold_composer(
        &mut self,
        core: &mut ModelCore,
        by: SurfaceId,
        conv: Option<&ConvId>,
        in_front: bool,
    ) {
        if let Some(conv) = conv
            && core.claim_composer(conv, by, in_front)
        {
            self.conversation.composer_mut().release(conv);
        }
        let composer = self.conversation.composer_mut();
        for held in composer.held() {
            if core.composer_elsewhere(&held, by) {
                composer.release(&held);
            }
        }
    }

    /// Tells the others what `by`'s box for `conv` holds that is not saved yet.
    pub(crate) fn report_composer(&mut self, core: &mut ModelCore, by: SurfaceId, conv: &ConvId) {
        let composer = self.conversation.composer_mut();
        let recording = composer.has_recording();
        let unsaved = composer.unsaved(conv);
        core.report_composer(conv, by, unsaved, recording);
    }

    /// A call connected: the microphone is its own now; what was recorded is kept.
    pub(crate) fn surface_call(&mut self) {
        let composer = self.conversation.composer_mut();
        // Once: holding what is kept already would take back the question about discarding it.
        if composer.mic_live() || composer.preview_playing() {
            composer.hold_recording();
        }
    }

    /// Whether a surface's kept recording is being listened to.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn surface_previews(&mut self) -> bool {
        self.conversation.composer_mut().preview_playing()
    }

    /// The surface may no longer be heard: the preview stops, the recording is kept.
    pub(crate) fn surface_hush_preview(&mut self) {
        let composer = self.conversation.composer_mut();
        if composer.preview_playing() {
            composer.hold_recording();
        }
    }

    /// A recording of a surface whose account is gone: thrown away, nothing saved.
    pub(crate) fn surface_drop_recording(&mut self) {
        self.conversation.composer_mut().drop_recording();
    }

    /// A surface's box goes out of sight or away: its draft is saved, a recording is not kept
    /// running where nobody sees it.
    pub(crate) fn surface_rest(&mut self, core: &mut ModelCore, by: SurfaceId, conv: &ConvId) {
        if !core.composer_elsewhere(conv, by) {
            let composer = self.conversation.composer_mut();
            composer.drop_recording();
            let save = composer.save_now(conv, core.state_mut());
            core.dispatch_all(save);
            core.rest_composer(conv, by);
        }
    }

    /// Readies this follower ([`UiApp::follower`]) to draw `account`'s chat on a surface with
    /// these settings, before anything of it is drawn.
    pub(crate) fn surface_prefs(&mut self, ctx: &Context, account: &str, prefs: AppPrefs) {
        self.account = Some(account.to_owned());
        self.attach.set_account(Some(account));
        self.mutes_known = (*prefs.mutes).clone();
        self.app_prefs = prefs;
        self.apply_app_prefs(ctx);
    }

    /// The settings as they are now, changes made on a surface among them.
    pub(crate) fn app_prefs(&self) -> &crate::app_prefs::AppPrefs {
        &self.app_prefs
    }

    #[cfg(test)]
    pub(crate) fn attach_mut(&mut self) -> &mut crate::attach::AttachUi {
        &mut self.attach
    }

    /// The surface may no longer show its chat: what was picked for it is dropped.
    pub(crate) fn surface_refuse_picks(&mut self) {
        self.attach.refuse_picks();
    }

    /// The surface is closing. With `keep`, what was picked waits for the chat's next view.
    pub(crate) fn surface_leave(&mut self, conv: &ConvId, keep: bool) {
        // Where the chat may no longer be seen, only the main window is told.
        #[cfg(not(target_arch = "wasm32"))]
        let conv = keep.then(|| conv.clone());
        #[cfg(target_arch = "wasm32")]
        let _ = conv;
        if keep {
            self.attach.park_picks();
        } else {
            self.attach.refuse_picks();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.file_jobs.unfinished() {
            crate::platform::deliver_notice(conv, crate::platform::Notice::NotDone);
        }
    }

    /// One frame of `conv` on a surface. The caller has checked that it may be shown.
    pub(crate) fn surface_draw(
        &mut self,
        ui: &mut Ui,
        core: &mut ModelCore,
        by: SurfaceId,
        conv: &ConvId,
        in_front: bool,
    ) {
        let ctx = ui.ctx().clone();
        self.hold_composer(core, by, Some(conv), in_front);
        crate::mute::publish(&ctx, &self.app_prefs.mutes);
        crate::mute::publish_exceptions(
            &ctx,
            &self.app_prefs.mute_exceptions,
            self.app_prefs.notify.muted_mentions,
        );
        crate::media::set_hold_foreign(&ctx, !self.app_prefs.pictures_from_anywhere);
        self.push_chat_prefs(&ctx);
        let commands = core.state_mut().load_apart(conv);
        core.dispatch_all(commands);
        #[cfg(not(target_arch = "wasm32"))]
        self.file_jobs.of_chat(conv);
        surface_notices(ui, conv);
        self.popout_body(ui, core, conv);
        self.report_composer(core, by, conv);
        let before = core.state().active().cloned();
        self.surface_dialogs(&ctx, core, conv);
        if core.state().active() != before.as_ref() {
            self.stay_on(core, conv, before);
        }
        let fetches = crate::media::after_frame(&ctx, core.state_mut());
        core.dispatch_all(fetches);
        let fetches = crate::voice::after_frame(&ctx, core.state_mut());
        core.dispatch_all(fetches);
        let fetches = crate::sticker_view::after_frame(&ctx, core.state_mut());
        core.dispatch_all(fetches);
        // Cards' layouts are asked for and parsed by the thread that draws them.
        let widgets = crate::widget_card::revision();
        let fetches = crate::widget_card::after_frame(core.state_mut());
        if widgets != crate::widget_card::revision() {
            ctx.request_repaint();
        }
        core.dispatch_all(fetches);
        // Each context has textures of its own.
        crate::emoji_art::keep(&ctx, core.state());
        // Videos do not play by themselves here: what the log noted is let go.
        crate::media::autoplay::discard_wanted();
    }

    /// Something drawn on this surface opened another chat: the main window shows that one, and
    /// the open conversation is `before` again.
    fn stay_on(&mut self, core: &mut ModelCore, conv: &ConvId, before: Option<ConvId>) {
        if let Some(other) = core.state().active().filter(|other| *other != conv) {
            self.surface_want = Some(Want::Chat(other.clone()));
        }
        core.state_mut().swap_active(before);
    }

    /// What this app's surface wants of the main window, once.
    pub(crate) fn take_surface_want(&mut self) -> Option<Want> {
        self.surface_want.take()
    }

    /// What the chat opens over itself and the main window's screens would draw: on a surface
    /// there are none, so it is drawn here.
    fn surface_dialogs(&mut self, ctx: &Context, core: &mut ModelCore, conv: &ConvId) {
        self.tools.show(ctx, core);
        self.todo.dialogs(ctx, core);
        self.translate_ui.show(ctx, core, &mut self.app_prefs);
        crate::snooze::show(ctx, core);
        // Where it goes is a chat of the main window's.
        self.collections.show(ctx, core);
        if let Some(command) = crate::e2ee_setup_ui::dialog(ctx, core.state()) {
            let command = core.state_mut().start_e2ee_setup(command);
            core.dispatch_all(command);
        }
        if let Some(action) = image_viewer::show(ctx, core.state()) {
            self.viewer_action(action, core);
        }
        if let Some((url, name)) = self
            .open_gate
            .show(ctx, &mut self.app_prefs.files, core.state())
        {
            let command = core.state_mut().open_file(&url, &name);
            core.dispatch_all(command);
        }
        // Before the dialogs that take `zalo.me` links.
        self.qr_scan.show(ctx);
        self.invite.show(ctx, core);
        if let Some(of) = self.invite.take_copy() {
            self.surface_want = Some(Want::CopyGroup(of));
        }
        if let Some(user) = self.invite.take_create_with() {
            self.surface_want = Some(Want::GroupWith(user));
        }
        crate::ocr::dialog::show(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let commands = self.file_jobs.poll(ctx, core.state_mut());
            core.dispatch_all(commands);
        }
        if let Some(other) = self.contacts.dialog(ctx, core) {
            self.surface_want = Some(Want::Chat(other));
        }
        // The web has no surfaces and no video player.
        #[cfg(target_arch = "wasm32")]
        let _ = conv;
        #[cfg(not(target_arch = "wasm32"))]
        if crate::video_viewer::of(conv) {
            self.show_video(ctx, core);
        }
        self.tidy_sent(ctx, core);
    }

    #[cfg(test)]
    pub(crate) fn composer(&self) -> &Composer {
        self.conversation.composer()
    }

    #[cfg(test)]
    pub(crate) fn composer_mut(&mut self) -> &mut Composer {
        self.conversation.composer_mut()
    }

    fn popout_body(&mut self, ui: &mut Ui, core: &mut ModelCore, conv: &ConvId) {
        // What is drawn here reads the open conversation: whether its pictures may be saved,
        // where a card's quick reply goes. While this window draws, that is its chat.
        let before = core.state_mut().swap_active(Some(conv.clone()));
        crate::presence::tick(ui.ctx(), core);
        ui.push_id(("popout", conv.as_str()), |ui| {
            self.conversation_pane(
                ui,
                core,
                conv,
                LayoutMode::for_width(ui.max_rect().width()),
                true,
            );
        });
        // The jump to a search result of this chat is made here, not in the main window.
        if let Some(((to, msg), _)) = &self.pending_jump
            && to == conv
            && self.conversation.jump_to_message(core.state(), conv, msg)
        {
            self.pending_jump = None;
            ui.ctx().request_repaint();
        }
        let surface = crate::host::on_surface(ui.ctx());
        match self.card_actions.show(ui.ctx(), core, &mut self.contacts) {
            Some(crate::card_actions::Nav::Messages) => self.section = Section::Messages,
            // The search's answer is on a page of the main window.
            Some(crate::card_actions::Nav::Contacts) if surface => {
                let find = ContactsAction::Find(self.contacts.typed_phone().to_owned());
                self.surface_want = Some(Want::Contacts(find));
            }
            Some(crate::card_actions::Nav::Contacts) => self.section = Section::Contacts,
            None => {}
        }
        crate::modal::restore_focus(ui.ctx());
        if surface {
            if crate::host::take_mic_asked(ui.ctx()) {
                self.surface_want = Some(Want::Chat(conv.clone()));
            }
            self.stay_on(core, conv, before);
        } else if core.state().active() == Some(conv) {
            // An action above may have opened another chat in the main window: that one stays.
            core.state_mut().swap_active(before);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.attach.poll_videos(ui.ctx(), core);
            self.attach.discard_trimmed(core.state());
        }
        if !self.attach.holding_files() {
            discard_copies(&self.attach.sent.take_done(core.state()));
        }
    }
}

#[cfg(test)]
#[path = "popout_tests.rs"]
mod tests;
/// What became of the files this chat's window saved, opened or attached: it has no banners.
/// Only its own notices: the window is over other apps, and the model's banners may name other
/// chats and files.
fn surface_notices(ui: &mut Ui, conv: &ConvId) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let notices = crate::platform::notices_of(conv);
        if notices.is_empty() {
            return;
        }
        egui::Panel::top("zalor-surface-notices").show(ui, |ui| {
            for notice in notices {
                ui.add(egui::Label::new(notice.text()).wrap());
            }
            let dismiss =
                crate::components::button::Button::secondary(crate::i18n::t("common.dismiss"));
            if dismiss.show(ui).clicked() {
                crate::platform::dismiss_notices(conv);
                ui.ctx().request_repaint();
            }
        });
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (ui, conv);
}
