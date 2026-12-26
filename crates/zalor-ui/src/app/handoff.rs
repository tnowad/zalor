//! Both ends of [`crate::host::handoff`]: what a surface's chat asks of the main window, and the
//! main window doing it.

use zalor_model::{ConvId, Session};

use super::UiApp;
use super::leave::Leave;
use crate::components::dialog::{Choice, ConfirmDialog};
use crate::contacts::ContactsAction;
use crate::conversation::ConversationAction;
use crate::host::handoff::Want;
use crate::i18n::{t, tf};
use crate::model::ModelCore;
use crate::rail::Section;

/// The part of `action`, taken in `conv`, that needs the main window.
pub(crate) fn needs_window(action: &ConversationAction, conv: &ConvId) -> Option<Want> {
    let call = |video| Want::Call {
        conv: conv.clone(),
        video,
    };
    match action {
        ConversationAction::Call => Some(call(false)),
        ConversationAction::VideoCall => Some(call(true)),
        ConversationAction::NewGroup => Some(Want::NewGroup),
        ConversationAction::SyncFromPhone => Some(Want::Sync(conv.clone())),
        ConversationAction::Contacts(
            action @ (ContactsAction::Report(_)
            | ContactsAction::DeleteChat(_)
            | ContactsAction::Open(_)
            | ContactsAction::Message { .. }
            | ContactsAction::Wish { .. }),
        ) => Some(Want::Contacts(action.clone())),
        _ => None,
    }
}

pub(crate) fn call_question(ctx: &egui::Context, name: &str, video: bool) -> Option<Choice> {
    let question = if video {
        "call.ask_video"
    } else {
        "call.ask_voice"
    };
    ConfirmDialog::new("zalor-call-ask", t("call.start"), t("call.start"))
        .width(360.0)
        .show(ctx, |ui| {
            ui.label(tf(question, &[("name", name)]));
        })
        .0
}

/// Other apps' windows are kept off the main window while its call question is up. The activity
/// is a native one, so it cannot refuse covered touches itself (Android 12 and later).
#[derive(Default)]
pub(super) struct OverlayGuard {
    /// Android was told to, and did.
    on: bool,
    /// The question was drawn in this frame.
    pub(super) asked: bool,
}

impl OverlayGuard {
    /// Call at the end of every frame: anything that did not draw the question (a lock or a
    /// sign-out) takes the guard back. Focus does not: in split screen the question stays
    /// visible without it.
    pub(super) fn frame_end(&mut self) {
        let want = std::mem::take(&mut self.asked);
        self.set(want, crate::platform::get().as_deref());
    }

    fn set(&mut self, want: bool, platform: Option<&dyn crate::platform::Platform>) {
        if want != self.on && platform.is_some_and(|p| p.hide_overlays(want)) {
            self.on = want;
        }
    }
}

/// The window closing, or a panic unwinding through it, leaves nothing hidden.
impl Drop for OverlayGuard {
    fn drop(&mut self) {
        if self.on {
            self.set(false, crate::platform::get().as_deref());
        }
    }
}

impl UiApp {
    /// The main window, signed in and unlocked: does what a surface asked for.
    pub(super) fn run_handoff(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        let Session::SignedIn(account) = core.state().session() else {
            return;
        };
        let account = account.user_id.as_str().to_owned();
        // Which chats are hidden is known first: none of them is opened for a wish.
        if core.state().hidden_known()
            && let Some(want) = core.wishes.take(&account)
        {
            self.take_up(core, want);
            ctx.request_repaint();
        }
        // One call question at a time: a call shortcut's goes first.
        if !self.call_ask.pending() {
            self.ask_call(ctx, core);
        }
    }

    /// The call shortcut's question was answered "Call": a surface's waiting one is not asked
    /// right after it.
    pub(crate) fn shortcut_confirmed(&mut self) {
        self.asking_call = None;
    }

    /// Whether a surface's call question is waiting.
    #[cfg(test)]
    pub(crate) fn asks_call(&self) -> bool {
        self.asking_call.is_some()
    }

    pub(crate) fn take_up(&mut self, core: &mut ModelCore, want: Want) {
        let chat = |conv| Leave::chat(conv, None, Some(Section::Messages));
        if let Want::Chat(conv) | Want::Sync(conv) | Want::Call { conv, .. } = &want {
            if core.state().is_hidden(conv) || core.state().hidden_withheld() {
                return;
            }
            self.kept_here = Some((conv.clone(), false));
        }
        match want {
            Want::Chat(conv) => self.leave(core, chat(conv)),
            Want::Sync(conv) => {
                self.leave(core, chat(conv));
                let command = core.state_mut().start_sync();
                core.dispatch_all(command);
            }
            Want::Call { conv, video } => {
                self.leave(core, chat(conv.clone()));
                self.asking_call = Some((conv, video));
            }
            Want::Contacts(ContactsAction::Report(of)) => {
                self.show_list(core);
                self.chat_list.ask_report(&of, core.state());
            }
            Want::Contacts(ContactsAction::DeleteChat(of)) => {
                self.show_list(core);
                self.chat_list.ask_delete(of);
            }
            Want::Contacts(action) => {
                if matches!(action, ContactsAction::Find(_)) {
                    self.section = Section::Contacts;
                }
                if let Some(conv) = self.contacts.handle(core, [action]) {
                    self.leave(core, chat(conv));
                }
            }
            Want::NewGroup => {
                self.show_list(core);
                self.chat_list.open_new_group();
            }
            Want::CopyGroup(of) => {
                self.show_list(core);
                self.chat_list.open_copy_group(of);
            }
            Want::GroupWith(user) => {
                self.show_list(core);
                let name = core.state().display_name(&user).to_owned();
                self.chat_list.open_group_with(user, name);
            }
        }
    }

    /// The chat list, whose dialogs a phone draws only while it is on screen.
    fn show_list(&mut self, core: &mut ModelCore) {
        if self.mode.single_pane() {
            self.leave(core, Leave::CloseChat);
        }
        self.section = Section::Messages;
    }

    fn ask_call(&mut self, ctx: &egui::Context, core: &mut ModelCore) {
        let Some((conv, video)) = self.asking_call.clone() else {
            return;
        };
        // Gone, or another chat was opened since.
        let Some(name) = core
            .state()
            .conversation(&conv)
            .filter(|_| core.state().active() == Some(&conv))
            .map(|c| c.name.clone())
        else {
            self.asking_call = None;
            return;
        };
        self.overlays.asked = true;
        let choice = call_question(ctx, &name, video);
        if choice == Some(Choice::Confirm) {
            let command = if video {
                core.state_mut().start_video_call(&conv)
            } else {
                core.state_mut().start_call(&conv)
            };
            core.dispatch_all(command);
        } else if choice.is_some() {
            // Not wanted after all: the chat may go back to its window.
            self.kept_here = None;
        }
        if choice.is_some() {
            self.asking_call = None;
        }
    }
}

#[cfg(test)]
mod overlay_tests {
    use super::OverlayGuard;
    use crate::platform::tests::Recorder;

    #[test]
    fn other_windows_are_kept_off_only_while_the_question_is_drawn() {
        let platform = Recorder::default();
        let mut guard = OverlayGuard::default();
        guard.set(false, Some(&platform));
        // Where the call to the system fails, nothing is recorded as hidden.
        guard.set(true, None);
        assert!(!guard.on);
        guard.set(true, Some(&platform));
        guard.set(true, Some(&platform));
        assert!(guard.on);
        guard.set(false, Some(&platform));
        assert_eq!(
            platform.calls(),
            ["overlays hidden true", "overlays hidden false"]
        );
    }
}
