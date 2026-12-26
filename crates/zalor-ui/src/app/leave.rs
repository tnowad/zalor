//! Leaving a chat while a voice message is being recorded. Where the user leaves on purpose,
//! "discard the recording?" comes first; wherever the recording bar is no longer on screen the
//! microphone is released and the recording is kept in its chat.

use zalor_model::{AccountsCommand, CallCommand, Command, ConvId, MsgId, Session};

use super::UiApp;
use crate::model::ModelCore;
use crate::rail::Section;
use crate::shortcuts::Action;
use crate::{image_viewer, layout, modal, time_fmt};

/// A way out of the open chat.
#[derive(Clone, Debug)]
pub(super) enum Leave {
    /// The header's back arrow.
    CloseChat,
    /// Another chat, the message in it to scroll to, and the section to show it in.
    Chat {
        conv: ConvId,
        msg: Option<MsgId>,
        section: Option<Section>,
        /// The PIN of this hidden chat was just given.
        pin_passed: bool,
    },
    Section(Section),
    Shortcut(Action),
    /// Another account takes the window.
    Account(AccountsCommand),
}

impl Leave {
    pub(super) fn chat(conv: ConvId, msg: Option<MsgId>, section: Option<Section>) -> Self {
        Self::Chat {
            conv,
            msg,
            section,
            pin_passed: false,
        }
    }
}

impl UiApp {
    /// Goes, or asks first when that would leave a recording behind.
    pub(super) fn leave(&mut self, core: &mut ModelCore, to: Leave) {
        // A hidden chat's PIN comes first: nothing moves, and nothing is asked about the
        // recording, until it is given.
        if let Leave::Chat {
            conv,
            pin_passed: false,
            ..
        } = &to
            && core.state().needs_pin(conv)
        {
            let commands = core.state_mut().open_conversation(conv);
            core.dispatch_all(commands);
            self.gated = Some(to);
            return;
        }
        let takes_chat_away = match &to {
            Leave::CloseChat | Leave::Shortcut(_) | Leave::Account(_) => true,
            Leave::Chat { conv, .. } => core.state().active() != Some(conv),
            // The other sections keep the conversation on screen.
            Leave::Section(s) => {
                matches!(s, Section::Contacts | Section::Cloud | Section::Gallery)
            }
        };
        if !(takes_chat_away && self.asks_before_leaving(to.clone())) {
            self.go(core, to);
        }
    }

    /// Draws the PIN question of a hidden chat and, once it is answered, goes there.
    pub(super) fn pin_gate(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        if let Some(opened) = self.hidden_gate.show(ctx, core) {
            let held = self
                .gated
                .take()
                .filter(|to| matches!(to, Leave::Chat { conv, .. } if *conv == opened));
            let (msg, section) = match held {
                Some(Leave::Chat { msg, section, .. }) => (msg, section),
                _ => (None, None),
            };
            let to = Leave::Chat {
                conv: opened,
                msg,
                section: section.or(Some(Section::Messages)),
                pin_passed: true,
            };
            self.leave(core, to);
        }
        if core.state().pin_request().is_none() {
            self.gated = None;
        }
    }

    /// Whether the recording bar is up, so the question was asked and `to` waits for it.
    pub(super) fn asks_before_leaving(&mut self, to: Leave) -> bool {
        if !self.recording_visible || !self.conversation.composer().has_recording() {
            return false;
        }
        self.leaving = Some(to);
        self.conversation.composer_mut().ask_discard_recording();
        true
    }

    fn go(&mut self, core: &mut ModelCore, to: Leave) {
        match to {
            Leave::CloseChat => {
                core.state_mut().close_conversation();
                self.info_drawer = false;
            }
            Leave::Chat {
                conv,
                msg,
                section,
                pin_passed,
            } => {
                if let Some(section) = section {
                    self.section = section;
                }
                // Only now: an unused pass must not outlive a "Cancel" on the way here.
                if pin_passed {
                    core.state_mut().allow_hidden(&conv);
                }
                let commands = core.state_mut().open_conversation(&conv);
                core.dispatch_all(commands);
                if let Some(msg) = msg {
                    self.pending_jump = Some(((conv, msg), time_fmt::now()));
                }
            }
            Leave::Section(section) => {
                if section == Section::Cloud && self.section != Section::Cloud {
                    self.enter_cloud(core);
                }
                self.section = section;
                self.noti_open = false;
                self.catch_up_open = false;
            }
            Leave::Shortcut(action) => self.run_shortcut(&egui::Context::default(), core, action),
            Leave::Account(command) => self.change_account(core, command),
        }
    }

    /// Run at the end of each frame: releases the microphone when the frame did not show the
    /// recording bar, and goes where the user was going once the recording was discarded.
    pub(super) fn after_recording_bar(&mut self, ctx: &egui::Context) {
        let composer = self.conversation.composer_mut();
        let drawn = composer.take_recording_shown();
        // Over the whole window: a viewer, and on a phone a dialog or the details page. The
        // discard question itself says what it is about.
        let discard = egui::Id::unique("zalor-voice-discard");
        let phone = layout::is_phone_dialog(ctx.content_rect().width());
        let viewer = image_viewer::is_open(ctx);
        #[cfg(not(target_arch = "wasm32"))]
        let viewer = viewer || crate::video_viewer::is_open();
        let covered = viewer
            || (self.info_drawer && self.mode.single_pane())
            || (phone && modal::drawn(ctx).iter().any(|id| *id != discard));
        self.recording_visible = drawn && !covered && !self.lock.is_locked();
        if !self.recording_visible && composer.recording_needs_bar() {
            composer.hold_recording();
            self.leaving = None;
            ctx.request_repaint();
        }
        if self.leaving.is_none() || composer.asking_discard() {
            return;
        }
        // Answered. "Cancel" keeps the recording, and the user stays.
        let discarded = !composer.has_recording();
        let to = self.leaving.take();
        if let Some(to) = to.filter(|_| discarded) {
            let model = self.model.clone();
            let mut core = model.lock();
            if matches!(core.state().session(), Session::SignedIn(_)) {
                self.go(&mut core, to);
            }
            ctx.request_repaint();
        }
    }

    /// Releases the microphone while there is no window to show it in: closed to the tray,
    /// minimized, locked, or (Android) in the background. The lock also pauses a preview that
    /// is playing: locked from the tray, no frame runs to do it.
    pub(super) fn release_unseen_mic(&mut self) {
        let background = self.model.lock().take_went_to_background();
        let locked = self.lock.is_locked();
        let unseen = background || !self.lifecycle.visible() || locked;
        self.release_unseen_check(unseen);
        let composer = self.conversation.composer();
        if unseen && (composer.mic_live() || (locked && composer.recording_needs_bar())) {
            self.conversation.composer_mut().hold_recording();
            self.leaving = None;
        }
    }

    /// The same for the check in Settings > Calls, which also ends with the session.
    fn release_unseen_check(&mut self, unseen: bool) {
        let mut core = self.model.lock();
        let signed_in = matches!(core.state().session(), Session::SignedIn(_));
        // Behind the lock or signed out, nobody is waiting for an answer any more.
        let keep_question = signed_in && !self.lock.is_locked();
        if (unseen || !signed_in)
            && let Some(on) = self.settings_page.calls.test.stop(keep_question)
        {
            core.dispatch(Command::Call(CallCommand::TestCamera { on }));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use zalor_model::app_lock::LockEntry;
    use zalor_model::{ClientEvent, Command, Conversation, ConversationKind, ListEvent, UserId};

    use super::super::back::tests::{CONV, Screen, record};
    use super::super::{Back, HeldOpen, Layer};
    use super::*;
    use crate::i18n::t;
    use crate::shell::ShellRequest;

    /// The chat is open and a voice message is being recorded in it.
    fn recording(width: f32) -> Screen {
        let mut s = Screen::with_chat(width);
        s.rig
            .events
            .send(ClientEvent::ConversationsLoaded(vec![other()]));
        record(&mut s);
        s.settle();
        assert!(live(&s) && s.rig.app.recording_visible);
        s
    }

    fn other() -> Conversation {
        Conversation::new(
            ConvId::new("u:lan"),
            ConversationKind::Direct {
                peer: UserId::new("lan"),
            },
            "Lan",
        )
    }

    fn live(s: &Screen) -> bool {
        s.rig.app.conversation.composer().mic_live()
    }

    fn kept(s: &Screen) -> bool {
        s.rig
            .app
            .conversation
            .composer()
            .is_recording(&ConvId::new(CONV))
    }

    fn active(s: &Screen) -> Option<ConvId> {
        s.rig.app.model().lock().state().active().cloned()
    }

    fn go(s: &mut Screen, to: Leave) {
        let model = s.rig.app.model().clone();
        s.rig.app.leave(&mut model.lock(), to);
        s.settle();
    }

    #[test]
    fn a_hand_over_that_does_not_happen_keeps_no_chat_in_the_app() {
        use crate::host::handoff::Want;
        // Stopped by the question about the recording, which is cancelled.
        let mut s = recording(1000.0);
        let model = s.rig.app.model().clone();
        let lan = ConvId::new("u:lan");
        s.rig
            .app
            .take_up(&mut model.lock(), Want::Chat(lan.clone()));
        s.settle();
        assert_eq!(s.rig.app.kept_here, Some((lan, false)), "while asked");
        s.click(t("common.cancel"));
        s.settle();
        assert_eq!(s.rig.app.kept_here, None);
        // A call that is not wanted after all.
        let mut s = Screen::with_chat(1000.0);
        let model = s.rig.app.model().clone();
        let conv = ConvId::new(CONV);
        let want = Want::Call { conv, video: false };
        s.rig.app.take_up(&mut model.lock(), want);
        s.settle();
        assert!(s.rig.app.kept_here.is_some());
        s.click(t("common.cancel"));
        assert_eq!(s.rig.app.kept_here, None);
    }

    #[test]
    fn the_camera_check_ends_with_no_window_to_show_it() {
        let cases: [fn(&mut Screen); 3] = [
            |s| {
                s.rig.app.lifecycle.request(ShellRequest::Hide);
            },
            |s| {
                Arc::make_mut(&mut s.rig.app.app_prefs.app_lock)
                    .set("me", LockEntry::with_iterations("1234", [3; 16], 20));
                let store = s.rig.app.app_prefs.app_lock.clone();
                assert!(s.rig.app.lock.lock_now("me", &store));
            },
            |s| {
                s.rig.events.send(ClientEvent::LoggedOut { reason: None });
                s.rig.pump();
            },
        ];
        for (i, unsee) in cases.into_iter().enumerate() {
            let mut s = Screen::with_chat(1000.0);
            s.rig.app.settings_page.calls.test.run_camera_for_test();
            s.rig.app.release_unseen_mic();
            assert!(s.rig.app.settings_page.calls.test.holds_camera(), "{i}");
            unsee(&mut s);
            s.rig.app.release_unseen_mic();
            assert!(!s.rig.app.settings_page.calls.test.holds_camera(), "{i}");
        }
    }

    /// Closed to the tray, the small window is what is left of the call; a lock hides it too.
    #[test]
    fn the_small_window_outlives_the_main_window() {
        fn painted(s: &mut Screen) -> bool {
            let ctx = s.ctx.clone();
            let app = &mut s.rig.app;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let ctx = ui.ctx().clone();
                app.call_window_from_tray(&ctx);
            });
            out.textures_delta.clear();
            out.shapes
                .iter()
                .any(|c| matches!(&c.shape, egui::Shape::Text(t) if t.galley.text() == t_open()))
        }
        fn t_open() -> &'static str {
            t("call.open_call")
        }
        let mut s = Screen::with_chat(1000.0);
        s.rig.events.send(ClientEvent::CallStarted {
            call_id: 5,
            conv: ConvId::new(CONV),
            peer: UserId::new("lan"),
            video: false,
        });
        s.settle();
        s.ctx.set_embed_viewports(false);
        let call = s
            .rig
            .app
            .model()
            .lock()
            .state()
            .call()
            .cloned()
            .expect("a call");
        s.rig.app.video.pop_out(&call);
        s.rig.app.lifecycle.request(ShellRequest::Hide);
        painted(&mut s);
        assert!(painted(&mut s));
        Arc::make_mut(&mut s.rig.app.app_prefs.app_lock)
            .set("me", LockEntry::with_iterations("1234", [3; 16], 20));
        let store = s.rig.app.app_prefs.app_lock.clone();
        assert!(s.rig.app.lock.lock_now("me", &store));
        assert!(!painted(&mut s), "over a locked app");
    }

    #[test]
    fn picture_in_picture_keeps_a_hidden_chats_picture_to_itself() {
        let s = Screen::with_chat(1000.0);
        let model = s.rig.app.model().clone();
        let conv = ConvId::new(CONV);
        let private = |core: &ModelCore| s.rig.app.picture_private(core.state(), &conv);
        model
            .lock()
            .apply(ClientEvent::List(ListEvent::HiddenSet(Vec::new())));
        assert!(!private(&model.lock()));
        model
            .lock()
            .apply(ClientEvent::List(ListEvent::HiddenSet(vec![conv.clone()])));
        assert!(private(&model.lock()));
    }

    /// The click that starts a recording draws no bar in its own frame.
    #[test]
    fn the_frame_that_starts_a_recording_keeps_it() {
        let mut s = Screen::with_chat(1000.0);
        s.rig
            .app
            .conversation
            .composer_mut()
            .click_record_for_test(&ConvId::new(CONV));
        let ctx = s.ctx.clone();
        s.rig.app.after_recording_bar(&ctx);
        assert!(live(&s));
    }

    #[test]
    fn the_back_arrow_asks_before_discarding_a_recording() {
        let mut s = recording(360.0);
        s.click(crate::icons::CARET_LEFT);
        assert!(s.chat_open() && live(&s));
        s.click(t("common.cancel"));
        assert!(s.chat_open() && live(&s));
        assert!(s.rig.app.leaving.is_none());
        s.click(crate::icons::CARET_LEFT);
        s.click(t("voice_rec.discard"));
        assert!(!s.chat_open() && !kept(&s));
    }

    #[test]
    fn discard_after_back_deletes_the_recording_and_stays() {
        let mut s = recording(1000.0);
        s.back();
        s.click(t("voice_rec.discard"));
        assert!(s.chat_open() && !kept(&s) && !live(&s));
        assert_eq!(s.depth(), 1);
    }

    #[test]
    fn going_elsewhere_on_purpose_asks_first() {
        let lan = ConvId::new("u:lan");
        for to in [
            Leave::chat(lan.clone(), None, Some(Section::Messages)),
            Leave::Section(Section::Contacts),
            Leave::Shortcut(Action::NextConversation),
        ] {
            let mut s = recording(1000.0);
            go(&mut s, to);
            assert_eq!(active(&s), Some(ConvId::new(CONV)));
            assert_eq!(s.rig.app.section, Section::Messages);
            assert!(s.rig.app.conversation.composer().asking_discard() && live(&s));
            s.click(t("voice_rec.discard"));
            assert!(!kept(&s) && !live(&s));
            assert!(s.rig.app.section == Section::Contacts || active(&s) == Some(lan.clone()));
        }
    }

    #[test]
    fn a_notification_tap_asks_first() {
        let mut s = recording(1000.0);
        s.rig
            .events
            .send(ClientEvent::List(ListEvent::HiddenSet(vec![])));
        s.settle();
        s.rig.app.held_open = Some(HeldOpen {
            conv: ConvId::new("u:lan"),
            waiting: None,
        });
        s.settle();
        assert_eq!(active(&s), Some(ConvId::new(CONV)));
        s.click(t("voice_rec.discard"));
        assert_eq!(active(&s), Some(ConvId::new("u:lan")));
    }

    /// Wherever the bar goes without a question, the microphone is released and the recording
    /// waits in its chat.
    #[test]
    fn an_unseen_bar_releases_the_microphone_and_keeps_the_recording() {
        type Away = fn(&mut Screen);
        let cases: [(&str, f32, Away); 7] = [
            ("another chat", 1000.0, |s| {
                s.rig
                    .app
                    .model()
                    .lock()
                    .state_mut()
                    .open_conversation(&ConvId::new("u:lan"));
            }),
            ("section", 1000.0, |s| s.rig.app.section = Section::Contacts),
            ("lock", 1000.0, |s| {
                let store = Arc::make_mut(&mut s.rig.app.app_prefs.app_lock);
                store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
                let store = store.clone();
                assert!(s.rig.app.lock.lock_now("me", &store));
            }),
            ("call stage", 1000.0, |s| {
                s.rig.events.send(ClientEvent::CallStarted {
                    call_id: 5,
                    conv: ConvId::new(CONV),
                    peer: UserId::new("lan"),
                    video: true,
                });
            }),
            ("details page", 360.0, |s| s.rig.app.info_drawer = true),
            ("window closed", 1000.0, |s| {
                s.rig.app.lifecycle.observe(None, Some(true));
                let ctx = s.ctx.clone();
                s.rig.app.shell_logic(&ctx);
                assert!(!live(s), "without a frame");
            }),
            ("background", 1000.0, |s| {
                s.rig.app.model().lock().set_background(true);
                s.rig.app.model().lock().set_background(false);
                let ctx = s.ctx.clone();
                s.rig.app.shell_logic(&ctx);
                assert!(!live(s), "without a frame");
            }),
        ];
        for (name, width, away) in cases {
            let mut s = recording(width);
            away(&mut s);
            s.settle();
            assert!(!live(&s), "{name}");
            assert!(kept(&s), "{name}");
        }
    }

    fn hidden(s: &mut Screen, ids: &[&str]) {
        let ids = ids.iter().map(|id| ConvId::new(*id)).collect();
        for event in [
            ListEvent::HiddenSet(ids),
            ListEvent::HiddenPin(Some(zalor_model::pin_hash("1234"))),
        ] {
            s.rig.events.send(ClientEvent::List(event));
        }
        s.settle();
    }

    fn pin_request(s: &Screen) -> Option<ConvId> {
        s.rig.app.model().lock().state().pin_request().cloned()
    }

    fn enter_pin(s: &mut Screen) {
        s.frame(vec![egui::Event::Text("1234".into())]);
        s.settle();
        s.click(t("common.open"));
    }

    fn notification_tap(s: &mut Screen) {
        s.rig.app.held_open = Some(HeldOpen {
            conv: ConvId::new("u:lan"),
            waiting: None,
        });
        s.settle();
    }

    /// Back closes the PIN question and opens nothing; the recording is where it was.
    #[test]
    fn back_closes_the_pin_question_and_opens_nothing() {
        for width in [360.0, 1000.0] {
            let mut s = recording(width);
            hidden(&mut s, &["u:lan"]);
            notification_tap(&mut s);
            assert_eq!(pin_request(&s), Some(ConvId::new("u:lan")), "{width}");
            assert_eq!(s.layers()[0], Layer::Dialog);
            assert!(!s.rig.app.conversation.composer().asking_discard());
            assert_eq!(s.back(), Back::Escape);
            assert_eq!(pin_request(&s), None, "{width}");
            assert_eq!(active(&s), Some(ConvId::new(CONV)));
            assert!(kept(&s) && s.rig.app.gated.is_none() && s.rig.app.leaving.is_none());
        }
    }

    /// The PIN first, then "discard the recording?"; "Cancel" there leaves no pass behind.
    #[test]
    fn a_hidden_chat_asks_for_its_pin_then_about_the_recording() {
        let lan = ConvId::new("u:lan");
        let mut s = recording(1000.0);
        hidden(&mut s, &["u:lan"]);
        notification_tap(&mut s);
        enter_pin(&mut s);
        assert_eq!(active(&s), Some(ConvId::new(CONV)));
        assert!(s.rig.app.conversation.composer().asking_discard() && live(&s));
        s.click(t("common.cancel"));
        assert_eq!(active(&s), Some(ConvId::new(CONV)));
        assert!(s.rig.app.model().lock().state().needs_pin(&lan));
        notification_tap(&mut s);
        assert_eq!(pin_request(&s), Some(lan.clone()), "asked again");
        enter_pin(&mut s);
        s.click(t("voice_rec.discard"));
        assert_eq!(active(&s), Some(lan));
        assert!(!s.rig.app.conversation.composer().has_recording());
    }

    /// On a phone the PIN question covers the recording bar: the recording is kept in its chat.
    #[test]
    fn on_a_phone_the_pin_question_keeps_the_recording() {
        let mut s = recording(360.0);
        hidden(&mut s, &["u:lan"]);
        notification_tap(&mut s);
        assert!(!live(&s) && kept(&s));
        enter_pin(&mut s);
        assert_eq!(active(&s), Some(ConvId::new("u:lan")));
        assert!(kept(&s));
    }

    /// The open chat turns out to be hidden: it closes, the recording stops and nothing of it
    /// stays on screen.
    #[test]
    fn the_open_chat_turning_out_hidden_stops_its_recording() {
        for (width, asking) in [(360.0, false), (1000.0, false), (1000.0, true)] {
            let mut s = recording(width);
            if asking {
                s.back();
            }
            hidden(&mut s, &[CONV]);
            assert_eq!(active(&s), None, "{width}");
            assert!(!live(&s) && kept(&s), "{width}");
            assert!(!s.rig.app.conversation.composer().recording_needs_bar());
            assert!(s.layers().is_empty(), "{:?}", s.layers());
        }
    }

    /// While the hidden chats are being checked nothing opens, and Back has nothing to close.
    #[test]
    fn back_while_checking_the_hidden_chats_leaves() {
        let mut s = Screen::new(360.0);
        s.rig
            .events
            .send(ClientEvent::List(ListEvent::HiddenPending));
        s.settle();
        s.rig.app.held_open = Some(HeldOpen {
            conv: ConvId::new(CONV),
            waiting: None,
        });
        s.settle();
        assert!(s.rig.app.model().lock().state().hidden_withheld());
        assert!(s.layers().is_empty(), "{:?}", s.layers());
        assert_eq!(s.back(), Back::Leave);
        assert!(!s.chat_open() && pin_request(&s).is_none());
    }

    /// An Accept held by the app lock while a recording exists: the lock releases the
    /// microphone, and the answered call leaves the recording in its chat.
    #[test]
    fn a_held_accept_keeps_the_recording() {
        let mut s = recording(1000.0);
        s.rig.events.send(ClientEvent::CallIncoming {
            call_id: 9,
            conv: ConvId::new("u:lan"),
            peer: UserId::new("lan"),
            peer_name: "Lan".into(),
            video: false,
        });
        s.settle();
        let store = Arc::make_mut(&mut s.rig.app.app_prefs.app_lock);
        store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
        let store = store.clone();
        assert!(s.rig.app.lock.lock_now("me", &store));
        s.rig
            .app
            .call_request(&ShellRequest::AnswerCall { call_id: 9 });
        let ctx = s.ctx.clone();
        s.rig.app.shell_logic(&ctx);
        assert!(!live(&s), "without a frame");
        assert_eq!(s.rig.app.pending_accept, Some(9));
        s.settle();
        s.rig.commands.try_iter().for_each(drop);
        s.rig.app.app_prefs.app_lock = Arc::default();
        s.settle();
        s.rig.app.shell_logic(&ctx);
        s.settle();
        assert!(s.rig.commands.try_iter().any(|c| c == Command::AnswerCall));
        assert!(!live(&s) && kept(&s));
    }

    /// Closed to the tray, a playing preview goes on; locking there pauses it, though no
    /// frame runs.
    #[test]
    fn the_lock_pauses_a_playing_preview_without_a_frame() {
        let mut s = recording(1000.0);
        s.rig
            .app
            .conversation
            .composer_mut()
            .play_preview_for_test();
        s.rig.app.lifecycle.observe(None, Some(true));
        let ctx = s.ctx.clone();
        s.rig.app.shell_logic(&ctx);
        let playing =
            |s: &Screen| s.rig.app.conversation.composer().recording_needs_bar() && !live(s);
        assert!(playing(&s), "hidden alone leaves it playing");
        let store = Arc::make_mut(&mut s.rig.app.app_prefs.app_lock);
        store.set("me", LockEntry::with_iterations("1234", [3; 16], 20));
        let store = store.clone();
        assert!(s.rig.app.lock.lock_now("me", &store));
        s.rig.app.shell_logic(&ctx);
        assert!(!s.rig.app.conversation.composer().recording_needs_bar());
        assert!(kept(&s));
    }

    #[test]
    fn signing_out_drops_the_recording() {
        let mut s = recording(1000.0);
        s.rig.events.send(ClientEvent::LoggedOut { reason: None });
        s.settle();
        assert!(!s.rig.app.conversation.composer().has_recording());
    }
}
